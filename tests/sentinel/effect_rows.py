"""What the calls of catalog rows do, seen from the interpreter: the category (`net`, `db`, `fs`,
`subprocess`, `wait`) each row of `kb/ecosystem/*.toml` names among its `effects`.

A recipe calls the real library on servers and files of this machine. `Watch` records what a
call reaches: the interpreter's audit events, the sockets that carry data, the steps SQLite
takes, and the pipes of child processes. A row whose call reaches nothing must be `effects = []`.

`python tests/sentinel/effect_rows.py` runs the recipes whose library is installed and prints
every row it saw (exit status 0: the catalog says what each call did).
"""

from __future__ import annotations

import asyncio
import email
import gzip
import http.client
import http.server
import importlib.util
import inspect
import os
import signal
import smtplib
import socket
import sqlite3
import ssl
import stat
import subprocess
import sys
import tempfile
import threading
import tomllib
from collections.abc import Awaitable, Callable, Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import Any

KB_DIR = Path(__file__).resolve().parents[2] / "kb" / "ecosystem"
CATEGORIES = {"net", "db", "fs", "subprocess", "wait"}
# The category an effect of the older kinds implies.
IMPLIED = {
    "blocking_net": "net",
    "blocking_db": "db",
    "db_query": "db",
    "blocking_fs": "fs",
    "blocking_subprocess": "subprocess",
}
EVENTS = {
    "socket.connect": "net",
    "socket.bind": "net",
    "socket.sendto": "net",
    "socket.getaddrinfo": "net",
    "socket.gethostbyname": "net",
    "socket.getnameinfo": "net",
    "sqlite3.connect": "db",
    "subprocess.Popen": "subprocess",
    "os.posix_spawn": "subprocess",
    "os.fork": "subprocess",
    "os.forkpty": "subprocess",
    "os.exec": "subprocess",
    "os.kill": "subprocess",
    "open": "fs",
    "mmap.__new__": "fs",
    "os.listdir": "fs",
    "os.scandir": "fs",
    "os.mkdir": "fs",
    "os.remove": "fs",
    "os.rename": "fs",
    "os.rmdir": "fs",
    "os.truncate": "fs",
}
# What the interpreter and the libraries read of themselves: modules imported at the first call,
# the certificates of a TLS context, the entropy source, the line of this script a warning shows.
OWN_FILES = ("/lib/python", "site-packages", "dist-packages", "/dev/", "/etc/ssl", "/proc/", __file__)


def _own(file: Any) -> bool:
    """Whether `file` belongs to the interpreter, its libraries or this script."""
    return any(p in str(file) for p in OWN_FILES)


def said(entry: dict[str, Any]) -> set[str]:
    """The categories the row `entry` names, itself or through an older kind."""
    effects = entry.get("effects", [])
    return {IMPLIED.get(e, e) for e in effects} & CATEGORIES


def catalog() -> dict[str, dict[str, Any]]:
    """The `[[entries]]` rows of the catalog, by symbol."""
    rows: dict[str, dict[str, Any]] = {}
    for file in sorted(KB_DIR.glob("*.toml")):
        for entry in tomllib.loads(file.read_text(encoding="utf-8"))["entries"]:
            rows[entry["symbol"]] = entry
    return rows


class Watch:
    """The categories of what the calls made inside `row` and `waits` reach."""

    def __init__(self) -> None:
        self.seen: dict[str, set[str]] = {}
        self.raised: dict[str, str] = {}
        self.evidence: dict[str, set[str]] = {}
        # The port of a database server: a connection to it is `db`.
        self.database_ports: set[int] = set()
        self._on = False
        self._now: set[tuple[str, str]] = set()
        sys.addaudithook(self._audit)
        self._watch_sockets()
        self._watch_pipes()
        self._watch_sqlite()

    def reached(self, category: str, what: str) -> None:
        if self._on:
            self._now.add((category, what))

    def _audit(self, event: str, args: tuple[Any, ...]) -> None:
        category = EVENTS.get(event)
        if category is None or not self._on:
            return
        if event == "open" and isinstance(args[0], int):
            return
        if category == "fs" and args and _own(args[0]):
            return
        if event in ("socket.connect", "socket.bind"):
            category = self._peer(args[1]) or "net"
        self.reached(category, f"{event} {args[0]}" if category == "fs" and args else event)

    def _peer(self, address: Any) -> str | None:
        """The category of talking to `address`: none for a pair of sockets without a name."""
        if isinstance(address, tuple):
            return "db" if address[1] in self.database_ports else "net"
        return "net" if address else None

    def _watch_sockets(self) -> None:
        for name in (
            "send",
            "sendall",
            "sendto",
            "sendmsg",
            "recv",
            "recv_into",
            "recvfrom",
            "recvfrom_into",
            "recvmsg",
            "recvmsg_into",
            "accept",
        ):
            real = getattr(socket.socket, name)

            def call(sock: socket.socket, *args: Any, _real: Any = real, _name: str = name, **kwargs: Any) -> Any:
                if self._on:
                    try:
                        peer = sock.getsockname() if _name == "accept" else sock.getpeername()
                    except OSError:
                        peer = ("unconnected", 0)
                    if category := self._peer(peer):
                        self.reached(category, f"socket.{_name}")
                return _real(sock, *args, **kwargs)

            setattr(socket.socket, name, call)

    def watch_stat(self) -> None:
        """Count a look at a file's metadata too, which no audit event tells. Off by default:
        libraries look for their own files on the way."""
        stat_of = os.stat

        def watched_stat(path: Any, *args: Any, **kwargs: Any) -> os.stat_result:
            if not _own(path):
                self.reached("fs", f"os.stat {path}")
            return stat_of(path, *args, **kwargs)

        os.stat = watched_stat

    def _watch_pipes(self) -> None:
        for name, category in {"sendfile": "net", "waitpid": "subprocess"}.items():
            real = getattr(os, name)

            def made(*args: Any, _real: Any = real, _name: str = name, _category: str = category) -> Any:
                # The call may have begun in another thread before the row it belongs to.
                result = _real(*args)
                self.reached(_category, f"os.{_name}")
                return result

            setattr(os, name, made)
        for name in ("read", "write"):
            real = getattr(os, name)

            def call(fd: int, *args: Any, _real: Any = real, _name: str = name) -> Any:
                if self._on and stat.S_ISFIFO(os.fstat(fd).st_mode):
                    self.reached("subprocess", f"os.{_name} of a pipe")
                return _real(fd, *args)

            setattr(os, name, call)

    def _watch_sqlite(self) -> None:
        real = sqlite3.connect

        def connect(*args: Any, **kwargs: Any) -> sqlite3.Connection:
            connection = real(*args, **kwargs)
            connection.set_trace_callback(lambda sql: self.reached("db", f"sqlite: {sql[:40]}"))
            # A fetch runs no statement: the virtual machine goes on with the one that waits.
            connection.set_progress_handler(lambda: self.reached("db", "sqlite: a step"), 1)
            return connection

        sqlite3.connect = sqlite3.dbapi2.connect = connect

    @contextmanager
    def _watching(self, symbols: tuple[str, ...]) -> Iterator[None]:
        self._now, self._on = set(), True
        try:
            yield
        except Exception as error:  # noqa: BLE001 (a refused connection is an attempt seen)
            for symbol in symbols:
                self.raised[symbol] = f"{type(error).__name__}: {str(error)[:80]}"
        finally:
            self._on = False
            for symbol in symbols:
                self.seen.setdefault(symbol, set()).update(c for c, _ in self._now)
                self.evidence.setdefault(symbol, set()).update(w for _, w in self._now)

    def call(self, symbols: str, run: Callable[[], Any]) -> Any:
        """Call `run`, the call of the synchronous rows `symbols` (separated by spaces)."""
        result = None
        with self._watching(tuple(symbols.split())):
            result = run()
        return result

    async def row(self, symbols: str, run: Callable[[], Any]) -> Any:
        """Call `run`, the call of the rows `symbols`, await what it returns, and return that."""
        result = None
        with self._watching(tuple(symbols.split())):
            result = run()
            if inspect.isawaitable(result):
                result = await asyncio.wait_for(_awaited(result), 20)
            await asyncio.sleep(0)
        return result

    async def entered(self, symbols: str, run: Callable[[], Any]) -> None:
        """As `row`, with the `async with` over the result entered and left."""

        async def block() -> None:
            async with run():
                pass

        await self.row(symbols, block)

    async def waits(self, symbols: str, run: Callable[[], Awaitable[Any]], release: Callable[[], Any]) -> None:
        """Await the call `run` of the rows `symbols`, which ends only after `release`."""
        with self._watching(tuple(symbols.split())):
            waiting = asyncio.ensure_future(_awaited(run()))
            for _ in range(5):
                await asyncio.sleep(0)
            if not waiting.done():
                self.reached("wait", "suspended until released")
            released = release()
            if inspect.isawaitable(released):
                await released
            await asyncio.wait_for(waiting, 20)


async def _awaited(value: Awaitable[Any]) -> Any:
    return await value


class _Http(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        self.rfile.read(length)
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", "2")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(b"{}")

    do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = do_OPTIONS = do_GET

    def log_message(self, format: str, *args: Any) -> None:
        pass


class Servers:
    """An HTTP, an SMTP and an echo server in a child process, so that `Watch` sees the client."""

    def __enter__(self) -> Servers:
        self._child = subprocess.Popen([sys.executable, __file__, "--servers"], stdout=subprocess.PIPE, text=True)
        assert self._child.stdout
        self.http, self.smtp, self.echo = map(int, self._child.stdout.readline().split())
        self.url = f"http://127.0.0.1:{self.http}/"
        return self

    def __exit__(self, *_: object) -> None:
        self._child.kill()
        self._child.communicate()


def _serve() -> None:
    def smtp(conn: socket.socket) -> None:
        conn.sendall(b"220 ready\r\n")
        data = False
        for line in conn.makefile("rb"):
            word = line[:4].upper()
            if data:
                data = line != b".\r\n"
                if data:
                    continue
            elif word == b"DATA":
                data = True
                conn.sendall(b"354 go\r\n")
                continue
            replies = {
                b"EHLO": b"250-here\r\n250-STARTTLS\r\n250 AUTH PLAIN\r\n",
                b"AUTH": b"235 ok\r\n",
                b"STAR": b"502 no\r\n",
                b"QUIT": b"221 bye\r\n",
            }
            conn.sendall(replies.get(word, b"250 ok\r\n"))

    def echo(conn: socket.socket) -> None:
        while chunk := conn.recv(4096):
            conn.sendall(chunk)

    def accept(handler: Callable[[socket.socket], None]) -> int:
        listener = socket.create_server(("127.0.0.1", 0))

        def loop() -> None:
            while True:
                conn, _ = listener.accept()
                threading.Thread(target=handler, args=(conn,), daemon=True).start()

        threading.Thread(target=loop, daemon=True).start()
        return listener.getsockname()[1]

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _Http)
    print(server.server_port, accept(smtp), accept(echo), flush=True)
    server.serve_forever()


async def stdlib(watch: Watch, servers: Servers, tmp: Path) -> None:
    import bz2
    import logging.handlers
    import lzma
    import mmap
    import tarfile

    address = ("127.0.0.1", servers.echo)
    (tmp / "data").write_bytes(b"x" * 100)

    sock = watch.call("socket.socket", socket.socket)
    watch.call("socket.socket.connect", lambda: sock.connect(address))
    for name, args in {
        "sendall": (b"abc",),
        "send": (b"abc",),
        "recv": (1,),
        "recv_into": (bytearray(1),),
        "recvfrom": (1,),
        "recvfrom_into": (bytearray(1),),
        "recvmsg": (1,),
        "sendmsg": ([b"abc"],),
        "recvmsg_into": ([bytearray(1)],),
    }.items():
        watch.call(f"socket.socket.{name}", lambda: getattr(sock, name)(*args))
    with open(tmp / "data", "rb") as data:
        watch.call("socket.socket.sendfile", lambda: sock.sendfile(data))
    sock.close()
    with socket.socket() as other:
        watch.call("socket.socket.connect_ex", lambda: other.connect_ex(address))
    with socket.socket(type=socket.SOCK_DGRAM) as datagram, socket.socket() as listener:
        watch.call("socket.socket.sendto", lambda: datagram.sendto(b"x", address))
        watch.call("socket.socket.bind", lambda: listener.bind(("127.0.0.1", 0)))
        listener.listen()
        with socket.create_connection(listener.getsockname()):
            watch.call("socket.socket.accept", listener.accept)[0].close()
    watch.call("socket.create_connection", lambda: socket.create_connection(address)).close()
    watch.call("socket.create_server", lambda: socket.create_server(("127.0.0.1", 0))).close()

    client = http.client.HTTPConnection("127.0.0.1", servers.http)
    watch.call("http.client.HTTPConnection.connect", client.connect)
    watch.call("http.client.HTTPConnection.request", lambda: client.request("GET", "/"))
    watch.call("http.client.HTTPConnection.getresponse", client.getresponse).read()
    client.putrequest("GET", "/")
    watch.call("http.client.HTTPConnection.endheaders", client.endheaders)
    watch.call("http.client.HTTPConnection.send", lambda: client.send(b"x"))
    client.close()

    # Without a host it connects nowhere, and still looks up the name of this machine.
    mail = watch.call("smtplib.SMTP", smtplib.SMTP)
    watch.call("smtplib.SMTP.connect", lambda: mail.connect("127.0.0.1", servers.smtp))
    message = email.message_from_string("From: a@b\nTo: c@d\n\ntext")
    for name, args in {
        "ehlo": (),
        "helo": (),
        "noop": (),
        "sendmail": ("a@b", ["c@d"], "text"),
        "send_message": (message,),
        "login": ("a", "b"),
        "starttls": (),
        "docmd": ("NOOP",),
        "quit": (),
    }.items():
        watch.call(f"smtplib.SMTP.{name}", lambda: getattr(mail, name)(*args))

    for module in (gzip, bz2, lzma):
        path = tmp / module.__name__
        watch.call(f"{module.__name__}.open", lambda: module.open(path, "wb")).close()
    watch.call("tarfile.open", lambda: tarfile.open(tmp / "t.tar", "w")).close()
    with open(tmp / "data", "rb") as data:
        watch.call("mmap.mmap", lambda: mmap.mmap(data.fileno(), 0, access=mmap.ACCESS_READ)).close()
    for name in (
        "FileHandler",
        "handlers.RotatingFileHandler",
        "handlers.TimedRotatingFileHandler",
        "handlers.WatchedFileHandler",
    ):
        made = logging.handlers if name.startswith("handlers.") else logging
        watch.call(f"logging.{name}", lambda: getattr(made, name.rsplit(".")[-1])(tmp / name)).close()

    reader, writer = await watch.row("asyncio.open_connection", lambda: asyncio.open_connection(*address))
    await watch.row("asyncio.StreamWriter.write", lambda: writer.write(b"one\ntwo\nthree\nfour\nfive"))
    await watch.row("asyncio.StreamReader.readline", reader.readline)
    # Past the high-water mark `drain` sends what `write` left in the buffer.
    writer.write(b"x" * 10_000_000)
    draining = asyncio.create_task(reader.read(10_000_000))
    await watch.row("asyncio.StreamWriter.drain", writer.drain)
    draining.cancel()
    await watch.row("asyncio.StreamWriter.writelines", lambda: writer.writelines([b"x"]))
    writer.close()
    unix = str(tmp / "unix")

    def ignore(*_: object) -> None:
        pass

    (await watch.row("asyncio.start_server", lambda: asyncio.start_server(ignore, "127.0.0.1", 0))).close()
    listening = await watch.row("asyncio.start_unix_server", lambda: asyncio.start_unix_server(ignore, unix))
    (await watch.row("asyncio.open_unix_connection", lambda: asyncio.open_unix_connection(unix)))[1].close()

    loop, protocol = asyncio.get_running_loop(), asyncio.Protocol
    for name, call in {
        "create_connection": lambda: loop.create_connection(protocol, *address),
        "create_unix_connection": lambda: loop.create_unix_connection(protocol, unix),
        "create_server": lambda: loop.create_server(protocol, "127.0.0.1", 0),
        "create_unix_server": lambda: loop.create_unix_server(protocol, str(tmp / "unix2")),
        "create_datagram_endpoint": lambda: loop.create_datagram_endpoint(asyncio.DatagramProtocol, ("127.0.0.1", 0)),
        "getaddrinfo": lambda: loop.getaddrinfo("127.0.0.1", 80),
        "getnameinfo": lambda: loop.getnameinfo(("127.0.0.1", 80)),
    }.items():
        await watch.row(f"asyncio.AbstractEventLoop.{name} asyncio.BaseEventLoop.{name}", call)
    listening.close()
    with socket.socket() as own, socket.create_server(("127.0.0.1", 0)) as server:
        own.setblocking(False)
        server.setblocking(False)
        for name, call in {
            "sock_connect": lambda: loop.sock_connect(own, address),
            "sock_sendall": lambda: loop.sock_sendall(own, b"abc"),
            "sock_recv": lambda: loop.sock_recv(own, 1),
            "sock_recv_into": lambda: loop.sock_recv_into(own, bytearray(1)),
        }.items():
            await watch.row(f"asyncio.AbstractEventLoop.{name} asyncio.BaseEventLoop.{name}", call)
        with socket.create_connection(server.getsockname()):
            name = "sock_accept"
            accepted = await watch.row(
                f"asyncio.AbstractEventLoop.{name} asyncio.BaseEventLoop.{name}", lambda: loop.sock_accept(server)
            )
            accepted[0].close()

    child = [sys.executable, "-c", "print(input())"]
    pipes = {"stdin": subprocess.PIPE, "stdout": subprocess.PIPE}
    started = await watch.row("asyncio.create_subprocess_exec", lambda: asyncio.create_subprocess_exec(*child, **pipes))
    await watch.row("asyncio.subprocess.Process.communicate", lambda: started.communicate(b"x\n"))
    for name, args in {"terminate": (), "kill": (), "send_signal": (signal.SIGTERM,)}.items():
        started = await watch.row(
            "asyncio.create_subprocess_shell", lambda: asyncio.create_subprocess_shell("sleep 20")
        )
        await watch.row(f"asyncio.subprocess.Process.{name}", lambda: getattr(started, name)(*args))
        await started.wait()
        popen = watch.call("subprocess.Popen", lambda: subprocess.Popen(["sleep", "20"]))
        watch.call(f"subprocess.Popen.{name}", lambda: getattr(popen, name)(*args))
        popen.wait()

    for name in ("posix_spawn", "posix_spawnp"):
        os.waitpid(watch.call(f"os.{name}", lambda: getattr(os, name)("/bin/sh", ["sh", "-c", ":"], {})), 0)
    # The program is missing, so the call fails where it would have replaced this one.
    none = str(tmp / "none")
    for name in ("execl", "execlp", "execle", "execlpe", "execv", "execvp", "execve", "execvpe"):
        rest = (["none"] if name[4] == "v" else "none", *([{}] if name.endswith("e") else []))
        watch.call(f"os.{name}", lambda: getattr(os, name)(none, *rest))

    def fork(name: str) -> None:
        pid = getattr(os, name)()
        pid, terminal = pid if isinstance(pid, tuple) else (pid, None)
        if not pid:
            os._exit(0)
        os.waitpid(pid, 0)
        if terminal is not None:
            os.close(terminal)

    for name in ("fork", "forkpty"):
        watch.call(f"os.{name}", lambda: fork(name))
    started = await asyncio.create_subprocess_exec("sleep", "0.5")
    await watch.row("asyncio.subprocess.Process.wait", started.wait)

    await watch.waits("asyncio.sleep", lambda: asyncio.sleep(0.05), lambda: None)

    async def nothing() -> None:
        pass

    await watch.row("asyncio.gather", lambda: asyncio.gather(nothing()))
    await watch.row("asyncio.wait_for", lambda: asyncio.wait_for(nothing(), 1))
    # The rows of these two repeat the ones of the class they extend, seen above without TLS.
    assert issubclass(ssl.SSLSocket, socket.socket)
    assert issubclass(http.client.HTTPSConnection, http.client.HTTPConnection)


async def httpx(watch: Watch, servers: Servers, tmp: Path) -> None:
    import httpx

    url = servers.url
    # The first client imports the modules the next ones find loaded.
    httpx.AsyncClient()
    client = await watch.row("httpx.AsyncClient", httpx.AsyncClient)
    for name in ("get", "post", "put", "delete", "patch", "head", "options"):
        await watch.row(f"httpx.AsyncClient.{name}", lambda: getattr(client, name)(url))
    await watch.row("httpx.AsyncClient.request", lambda: client.request("GET", url))
    await watch.row("httpx.AsyncClient.send", lambda: client.send(client.build_request("GET", url)))
    await watch.entered("httpx.AsyncClient.stream", lambda: client.stream("GET", url))
    await client.aclose()


async def aiohttp(watch: Watch, servers: Servers, tmp: Path) -> None:
    import aiohttp

    url = servers.url
    session = await watch.row("aiohttp.ClientSession", aiohttp.ClientSession)
    for name in ("get", "post", "put", "delete", "patch", "head", "options"):
        await watch.entered(f"aiohttp.ClientSession.{name}", lambda: getattr(session, name)(url))
    await watch.entered("aiohttp.ClientSession.request", lambda: session.request("GET", url))
    await watch.entered("aiohttp.request", lambda: aiohttp.request("GET", url))
    await session.close()


async def aiofiles(watch: Watch, servers: Servers, tmp: Path) -> None:
    # `aiofiles.os` keeps the functions of `os` it finds when it is imported.
    watch.watch_stat()
    import aiofiles
    import aiofiles.os
    import aiofiles.tempfile

    path = tmp / "aio"
    path.write_text("x")
    await watch.entered("aiofiles.open", lambda: aiofiles.open(path))
    await watch.entered("aiofiles.tempfile.TemporaryFile", aiofiles.tempfile.TemporaryFile)
    await watch.entered("aiofiles.tempfile.NamedTemporaryFile", aiofiles.tempfile.NamedTemporaryFile)
    await watch.entered("aiofiles.tempfile.TemporaryDirectory", aiofiles.tempfile.TemporaryDirectory)
    for name, args in {
        "listdir": (tmp,),
        "scandir": (tmp,),
        "mkdir": (tmp / "d",),
        "makedirs": (tmp / "e" / "f",),
        "rename": (path, tmp / "aio2"),
        "replace": (tmp / "aio2", path),
        "rmdir": (tmp / "d",),
        "stat": (path,),
        "remove": (path,),
        "unlink": (tmp / "none",),
    }.items():
        await watch.row(f"aiofiles.os.{name}", lambda: getattr(aiofiles.os, name)(*args))
    for name in ("exists", "isfile", "isdir", "getsize", "getmtime"):
        await watch.row(f"aiofiles.os.path.{name}", lambda: getattr(aiofiles.os.path, name)(tmp))


async def aiosqlite(watch: Watch, servers: Servers, tmp: Path) -> None:
    import aiosqlite

    db = await watch.row("aiosqlite.connect", lambda: aiosqlite.connect(tmp / "a.db"))
    await watch.row("aiosqlite.Connection.execute", lambda: db.execute("create table t (x)"))
    insert = "insert into t values (?)"
    await watch.row("aiosqlite.Connection.executemany", lambda: db.executemany(insert, [(1,), (2,)]))
    await watch.row("aiosqlite.Connection.commit", db.commit)
    await watch.row("aiosqlite.Connection.execute_insert", lambda: db.execute_insert(insert, (3,)))
    await watch.row("aiosqlite.Connection.rollback", db.rollback)
    await watch.row("aiosqlite.Connection.execute_fetchall", lambda: db.execute_fetchall("select x from t"))
    await watch.row("aiosqlite.Connection.executescript", lambda: db.executescript("select 1;"))
    cursor = await watch.row("aiosqlite.Connection.cursor", db.cursor)
    await watch.row("aiosqlite.Cursor.execute", lambda: cursor.execute("select x from t"))
    await watch.row("aiosqlite.Cursor.executemany", lambda: cursor.executemany(insert, [(4,)]))
    await watch.row("aiosqlite.Cursor.executescript", lambda: cursor.executescript("select 1;"))
    await db.executemany(insert, [(n,) for n in range(9)])
    for name, fetch in {
        "fetchone": cursor.fetchone,
        "fetchmany": lambda: cursor.fetchmany(3),
        "fetchall": cursor.fetchall,
        "__aiter__": lambda: anext(aiter(cursor)),
    }.items():
        await cursor.execute("select x from t")
        await watch.row(f"aiosqlite.Cursor.{name}", fetch)
    await db.close()


async def sqlalchemy(watch: Watch, servers: Servers, tmp: Path) -> None:
    from sqlalchemy import create_engine, text
    from sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker, create_async_engine
    from sqlalchemy.orm import Session, sessionmaker

    write = text("insert into t values (1)")
    engine = create_engine(f"sqlite:///{tmp}/s.db")
    with engine.begin() as connection:
        connection.execute(text("create table t (x)"))

    def used(begin: Callable[[], Any], run: Callable[[Any], Any]) -> Callable[[], None]:
        def block() -> None:
            with begin() as opened:
                run(opened)

        return block

    # A `with` over the result ends the transaction: the statement inside it is another row.
    with Session(engine) as session, engine.connect() as connection:
        watch.call("sqlalchemy.orm.Session.begin", used(session.begin, lambda _: session.execute(write)))
        watch.call("sqlalchemy.engine.Connection.begin", used(connection.begin, lambda _: connection.execute(write)))
        for name in ("rollback", "close"):
            session.execute(write)
            watch.call(f"sqlalchemy.orm.Session.{name}", getattr(session, name))
    watch.call("sqlalchemy.orm.sessionmaker.begin", used(sessionmaker(engine).begin, lambda s: s.execute(write)))

    lite = await watch.row(
        "sqlalchemy.ext.asyncio.create_async_engine",
        lambda: create_async_engine(f"sqlite+aiosqlite:///{tmp}/s.db"),
    )
    maker = await watch.row("sqlalchemy.ext.asyncio.async_sessionmaker", lambda: async_sessionmaker(lite))
    made = await watch.row("sqlalchemy.ext.asyncio.async_sessionmaker.__call__", maker)
    await watch.entered("sqlalchemy.ext.asyncio.AsyncEngine.connect", lite.connect)
    await lite.dispose()
    for name in ("rollback", "close"):
        await made.execute(write)
        await watch.row(f"sqlalchemy.ext.asyncio.AsyncSession.{name}", getattr(AsyncSession(lite), name))
        await watch.row(f"sqlalchemy.ext.asyncio.AsyncSession.{name}", getattr(made, name))
    await lite.dispose()


async def anyio(watch: Watch, servers: Servers, tmp: Path) -> None:
    import anyio
    import anyio.lowlevel

    address = ("127.0.0.1", servers.echo)
    (tmp / "any").write_text("x")
    await (await watch.row("anyio.connect_tcp", lambda: anyio.connect_tcp(*address))).aclose()
    await watch.row("anyio.getaddrinfo", lambda: anyio.getaddrinfo("127.0.0.1", 80))
    await (await watch.row("anyio.open_file", lambda: anyio.open_file(tmp / "any"))).aclose()
    await watch.row("anyio.run_process", lambda: anyio.run_process(["true"]))
    for name, args in {"terminate": (), "kill": (), "send_signal": (signal.SIGTERM,)}.items():
        process = await watch.row("anyio.open_process", lambda: anyio.open_process(["sleep", "20"]))
        await watch.row(f"anyio.abc.Process.{name}", lambda: getattr(process, name)(*args))
        await process.wait()
    await watch.waits("anyio.sleep", lambda: anyio.sleep(0.05), lambda: None)
    event, limiter = anyio.Event(), anyio.CapacityLimiter(1)
    await watch.waits("anyio.Event.wait", event.wait, event.set)
    for name, make in {
        "Lock": anyio.Lock,
        "Semaphore": lambda: anyio.Semaphore(1),
        "Condition": anyio.Condition,
    }.items():
        for method in ("acquire", "__aenter__"):
            held = make()
            await held.acquire()
            await watch.waits(f"anyio.{name}.{method}", getattr(held, method), held.release)
    limiter.acquire_on_behalf_of_nowait("other")
    await watch.waits("anyio.CapacityLimiter.acquire", limiter.acquire, lambda: limiter.release_on_behalf_of("other"))
    send, receive = anyio.create_memory_object_stream[int](0)
    await watch.waits("anyio.streams.memory.MemoryObjectReceiveStream.receive", receive.receive, lambda: send.send(1))
    await watch.waits("anyio.streams.memory.MemoryObjectSendStream.send", lambda: send.send(1), receive.receive)
    await watch.entered("anyio.create_task_group", anyio.create_task_group)


# Each recipe with the modules that have to be installed for it.
RECIPES: dict[str, tuple[tuple[str, ...], Callable[[Watch, Servers, Path], Awaitable[None]]]] = {
    "stdlib": ((), stdlib),
    "httpx": (("httpx",), httpx),
    "aiohttp": (("aiohttp",), aiohttp),
    "aiofiles": (("aiofiles",), aiofiles),
    "aiosqlite": (("aiosqlite",), aiosqlite),
    "sqlalchemy": (("sqlalchemy", "aiosqlite", "greenlet"), sqlalchemy),
    "anyio": (("anyio",), anyio),
}


def installed(name: str) -> bool:
    return all(importlib.util.find_spec(module) for module in RECIPES[name][0])


def run(name: str) -> Watch:
    """What the calls of the recipe `name` did."""
    watch = Watch()
    with Servers() as servers, tempfile.TemporaryDirectory() as tmp:
        asyncio.run(RECIPES[name][1](watch, servers, Path(tmp)))
    return watch


def differences(watch: Watch, rows: dict[str, dict[str, Any]]) -> list[str]:
    """The rows `watch` saw whose `effects` do not name exactly the categories seen."""
    found = []
    for symbol, seen in sorted(watch.seen.items()):
        if symbol not in rows:
            found.append(f"{symbol}: no row, saw {sorted(seen)}")
        elif (names := said(rows[symbol])) != seen:
            found.append(
                f"{symbol}: the row names {sorted(names)}, saw {sorted(seen)} {sorted(watch.evidence[symbol])}"
            )
    return found


def main() -> int:
    if sys.argv[1:] == ["--servers"]:
        _serve()
    if len(sys.argv) == 2:
        watch, rows = run(sys.argv[1]), catalog()
        for symbol, seen in watch.seen.items():
            print(f"{symbol:60} {sorted(seen)} {sorted(watch.evidence[symbol])} {watch.raised.get(symbol, '')}")
        found = differences(watch, rows)
        print("\n".join(f"FAIL {line}" for line in found))
        return bool(found)
    # A recipe patches the sockets of its process, so each runs in one of its own.
    return max(subprocess.run([sys.executable, __file__, name]).returncode for name in RECIPES if installed(name))


if __name__ == "__main__":
    sys.exit(main())
