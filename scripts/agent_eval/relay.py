"""The one way out of the sandbox, for an agent whose model answers over the network.

Outside, `Relay` listens on a socket in a folder and connects to the hosts it was given, to no
others. Inside, where there is no network, this file run as a script takes the connections of the
command it starts and hands them to that socket:

    python relay.py PORT SOCKET COMMAND...

A client uses it as an HTTPS proxy (`CONNECT host:443`), so what it says stays encrypted.
"""

from __future__ import annotations

import shutil
import socket
import socketserver
import subprocess
import sys
import threading
from collections.abc import Collection
from pathlib import Path
from types import TracebackType

LONGEST_REQUEST = 8_192


class Relay:
    """Connects the inside of the sandbox with `hosts` (`api.example.com:443`)."""

    def __init__(self, folder: Path, hosts: Collection[str]) -> None:
        self.folder = folder
        self.hosts = frozenset(hosts)
        self.refused: list[str] = []
        shutil.copy(__file__, folder / "relay.py")
        self._server = _UnixServer(str(folder / "socket"), _Outside)
        self._server.relay = self

    def __enter__(self) -> Relay:
        threading.Thread(target=self._server.serve_forever, daemon=True).start()
        return self

    def __exit__(
        self,
        kind: type[BaseException] | None,
        error: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        self._server.shutdown()
        self._server.server_close()


class _UnixServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True
    relay: Relay


class _Outside(socketserver.BaseRequestHandler):
    server: _UnixServer

    def handle(self) -> None:
        request = _head(self.request)
        method, _, rest = request.partition(b" ")
        target = rest.split(b" ")[0].decode("ascii", "replace")
        relay = self.server.relay
        if method != b"CONNECT" or target not in relay.hosts:
            relay.refused.append(target)
            self.request.sendall(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n")
            return
        host, _, port = target.rpartition(":")
        with socket.create_connection((host, int(port)), timeout=30) as upstream:
            upstream.settimeout(None)
            self.request.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
            join(self.request, upstream)


def _head(connection: socket.socket) -> bytes:
    """The request up to the empty line, or what came before the client closed."""
    head = b""
    while b"\r\n\r\n" not in head and len(head) < LONGEST_REQUEST:
        part = connection.recv(1_024)
        if not part:
            break
        head += part
    return head


def join(one: socket.socket, other: socket.socket) -> None:
    """Hand on what either side sends until both have closed."""
    back = threading.Thread(target=_copy, args=(other, one), daemon=True)
    back.start()
    _copy(one, other)
    back.join()


def _copy(source: socket.socket, target: socket.socket) -> None:
    try:
        while data := source.recv(65_536):
            target.sendall(data)
        target.shutdown(socket.SHUT_WR)
    except OSError:
        # The other side is gone. Closing both ends the copy in the other direction too.
        for end in (source, target):
            end.close()


class _TcpServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    path: str


class _Inside(socketserver.BaseRequestHandler):
    server: _TcpServer

    def handle(self) -> None:
        with socket.socket(socket.AF_UNIX) as out:
            out.connect(self.server.path)
            join(self.request, out)


def main(port: str, path: str, *command: str) -> int:
    with _TcpServer(("127.0.0.1", int(port)), _Inside) as server:
        server.path = path
        threading.Thread(target=server.serve_forever, daemon=True).start()
        return subprocess.run(command, check=False).returncode


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
