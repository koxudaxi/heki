"""The check of the `[[patches]]` rows for the functions of the standard library that change an
argument in place (`random.shuffle(x)`, `heapq.heappush(heap, item)`), used by
`verify_stdlib_kb.py`: the call of each row on the arguments of `CALLS` changes the argument at
the row's `object` and keeps the object, and the container method the row names (`method`) is one
the class of that argument has. A row without arguments here fails, so none is taken on trust."""

import array
import asyncio
import bz2
import collections
import gzip
import http.client
import io
import lzma
import multiprocessing
import os
import pickle
import random
import socket
import ssl
import struct
import sys
import tempfile
import zipfile

from context_token_rows import resolve_path

BYTES = b"0123456789abcdef"

# The Python release that added a function; an older interpreter has none to check.
SINCE = {
    "heapq.heapify_max": (3, 14),
    "heapq.heappush_max": (3, 14),
    "heapq.heappop_max": (3, 14),
    "heapq.heappushpop_max": (3, 14),
    "heapq.heapreplace_max": (3, 14),
    "os.readinto": (3, 14),
    "compression.zstd.ZstdFile.readinto": (3, 14),
    "compression.zstd.ZstdFile.readinto1": (3, 14),
    "tty.cfmakeraw": (3, 12),
    "tty.cfmakecbreak": (3, 12),
}


def buffer():
    return bytearray(len(BYTES))


def descending():
    return list(range(20, 0, -1))


def ascending():
    return list(range(1, 21))


def file_holding(data):
    file = tempfile.TemporaryFile(buffering=0)
    file.write(data)
    file.seek(0)
    return file


def compressed(module):
    """A file of `module` over its own compressed `BYTES`."""
    file = tempfile.TemporaryFile()
    file.write(module.compress(BYTES))
    file.seek(0)
    return module.open(file)


def zstd_file():
    from compression import zstd

    return compressed(zstd)


def member():
    """The one member of a zip archive, opened to read."""
    archive = zipfile.ZipFile(io.BytesIO(), "w")
    archive.writestr("member", BYTES)
    return archive.open("member")


def pair():
    return io.BufferedRWPair(file_holding(BYTES), io.FileIO(os.devnull, "w"))


def connected():
    ours, theirs = socket.socketpair()
    theirs.sendall(BYTES)
    return ours


def datagrams():
    ours, theirs = socket.socketpair(type=socket.SOCK_DGRAM)
    theirs.send(BYTES)
    return ours


def connection():
    ours, theirs = multiprocessing.Pipe()
    theirs.send_bytes(BYTES)
    return ours


def response():
    sock = connected()
    answer = http.client.HTTPResponse(sock)
    answer.fp, answer.length, answer.chunked = io.BytesIO(BYTES), len(BYTES), False
    return answer


def tls_socket():
    """A TLS socket that reads the plain socket below it: a connection needs a certificate."""
    sock = ssl.create_default_context().wrap_socket(
        connected(), do_handshake_on_connect=False, server_hostname="localhost"
    )
    sock._sslobj = None
    return sock


def descriptor():
    file, path = tempfile.mkstemp()
    os.unlink(path)
    os.write(file, BYTES)
    os.lseek(file, 0, os.SEEK_SET)
    return file


def spooled():
    file = tempfile.SpooledTemporaryFile()
    file.write(BYTES)
    file.seek(0)
    return file


def on_loop(method, sock, into):
    """Run a coroutine method of an event loop on `sock` and the buffer `into`."""

    async def run():
        sock.setblocking(False)
        await getattr(asyncio.get_running_loop(), method)(sock, into)

    asyncio.run(run())


def terminal_attributes():
    """The list `termios.tcgetattr` gives, every flag set and every control character zero."""
    flags = 0xFFFF
    return [flags, flags, flags, flags, 0, 0, [b"\0"] * 32]


# The receiver of a method (`None` for a function) and the arguments of the call, made anew.
CALLS = {
    "random.shuffle": lambda: (None, [descending()]),
    "random.Random.shuffle": lambda: (random.Random(1), [descending()]),
    "random.SystemRandom.shuffle": lambda: (random.SystemRandom(), [descending()]),
    "heapq.heapify": lambda: (None, [descending()]),
    "heapq.heappush": lambda: (None, [ascending(), 0]),
    "heapq.heappop": lambda: (None, [ascending()]),
    "heapq.heappushpop": lambda: (None, [ascending(), 5]),
    "heapq.heapreplace": lambda: (None, [ascending(), 5]),
    "heapq.heapify_max": lambda: (None, [ascending()]),
    "heapq.heappush_max": lambda: (None, [descending(), 30]),
    "heapq.heappop_max": lambda: (None, [descending()]),
    "heapq.heappushpop_max": lambda: (None, [descending(), 5]),
    "heapq.heapreplace_max": lambda: (None, [descending(), 5]),
    "bisect.insort": lambda: (None, [ascending(), 5]),
    "bisect.insort_left": lambda: (None, [ascending(), 5]),
    "bisect.insort_right": lambda: (None, [ascending(), 5]),
    "operator.setitem": lambda: (None, [{}, "k", 1]),
    "operator.delitem": lambda: (None, [{"k": 1}, "k"]),
    "operator.iadd": lambda: (None, [[1], [2]]),
    "operator.iconcat": lambda: (None, [[1], [2]]),
    "operator.imul": lambda: (None, [[1], 2]),
    "operator.ior": lambda: (None, [{1}, {2}]),
    "operator.iand": lambda: (None, [{1, 2}, {2}]),
    "operator.isub": lambda: (None, [{1, 2}, {2}]),
    "operator.ixor": lambda: (None, [{1, 2}, {2}]),
    "struct.pack_into": lambda: (None, ["i", buffer(), 0, 7]),
    "struct.Struct.pack_into": lambda: (struct.Struct("i"), [buffer(), 0, 7]),
    "io.FileIO.readinto": lambda: (file_holding(BYTES), [buffer()]),
    "io.RawIOBase.readinto": lambda: (file_holding(BYTES), [buffer()]),
    "io.BufferedIOBase.readinto": lambda: (io.BytesIO(BYTES), [buffer()]),
    "io.BufferedIOBase.readinto1": lambda: (io.BytesIO(BYTES), [buffer()]),
    "io.BytesIO.readinto": lambda: (io.BytesIO(BYTES), [buffer()]),
    "io.BytesIO.readinto1": lambda: (io.BytesIO(BYTES), [buffer()]),
    "io.BufferedReader.readinto": lambda: (io.BufferedReader(file_holding(BYTES)), [buffer()]),
    "io.BufferedReader.readinto1": lambda: (io.BufferedReader(file_holding(BYTES)), [buffer()]),
    "io.BufferedRandom.readinto": lambda: (io.BufferedRandom(file_holding(BYTES)), [buffer()]),
    "io.BufferedRandom.readinto1": lambda: (io.BufferedRandom(file_holding(BYTES)), [buffer()]),
    "io.BufferedRWPair.readinto": lambda: (pair(), [buffer()]),
    "io.BufferedRWPair.readinto1": lambda: (pair(), [buffer()]),
    "gzip.GzipFile.readinto": lambda: (compressed(gzip), [buffer()]),
    "gzip.GzipFile.readinto1": lambda: (compressed(gzip), [buffer()]),
    "bz2.BZ2File.readinto": lambda: (compressed(bz2), [buffer()]),
    "lzma.LZMAFile.readinto": lambda: (compressed(lzma), [buffer()]),
    "lzma.LZMAFile.readinto1": lambda: (compressed(lzma), [buffer()]),
    "compression.zstd.ZstdFile.readinto": lambda: (zstd_file(), [buffer()]),
    "compression.zstd.ZstdFile.readinto1": lambda: (zstd_file(), [buffer()]),
    "zipfile.ZipExtFile.readinto": lambda: (member(), [buffer()]),
    "zipfile.ZipExtFile.readinto1": lambda: (member(), [buffer()]),
    "tempfile.SpooledTemporaryFile.readinto": lambda: (spooled(), [buffer()]),
    "tempfile.SpooledTemporaryFile.readinto1": lambda: (spooled(), [buffer()]),
    "http.client.HTTPResponse.readinto1": lambda: (response(), [buffer()]),
    "http.client.HTTPResponse.readinto": lambda: (response(), [buffer()]),
    "socket.SocketIO.readinto": lambda: (socket.SocketIO(connected(), "r"), [buffer()]),
    "socket.socket.recv_into": lambda: (connected(), [buffer()]),
    "socket.socket.recvfrom_into": lambda: (datagrams(), [buffer()]),
    "ssl.SSLSocket.recv_into": lambda: (tls_socket(), [buffer()]),
    "multiprocessing.connection.Connection.recv_bytes_into": lambda: (connection(), [buffer()]),
    "os.readinto": lambda: (None, [descriptor(), buffer()]),
    "tty.cfmakeraw": lambda: (None, [terminal_attributes()]),
    "tty.cfmakecbreak": lambda: (None, [terminal_attributes()]),
    "pickletools.dis": lambda: (None, [pickle.dumps(["a"], 4), io.StringIO(), {}]),
    "wsgiref.util.setup_testing_defaults": lambda: (None, [{}]),
    "wsgiref.util.shift_path_info": lambda: (None, [{"PATH_INFO": "/a/b", "SCRIPT_NAME": ""}]),
}

# The coroutine methods, by the arguments they take.
ON_LOOP = {
    "sock_recv_into": connected,
    "sock_recvfrom_into": datagrams,
}

CONTAINERS = (list, dict, set, bytearray, collections.deque, array.array)


def change_row_failures(row):
    """The failures of the row `row`."""
    symbol = row["symbol"]
    if sys.version_info < SINCE.get(symbol, (3, 0)):
        return []
    at, method = row["object"], row.get("method", "")
    owner, _, name = symbol.rpartition(".")
    if name in ON_LOOP:
        into = buffer()
        on_loop(name, ON_LOOP[name](), into)
        return [] if into != buffer() else [f"{symbol}: the buffer is as before the call"]
    if symbol not in CALLS:
        return [f"{symbol}: no arguments in tests/sentinel/change_rows.py"]
    receiver, args = CALLS[symbol]()
    before = args[at].copy()
    getattr(resolve_path(owner) if receiver is None else receiver, name)(*args)
    failures = []
    if args[at] == before:
        failures.append(f"{symbol}: the argument {at} is as before the call")
    if method and not any(hasattr(kind, method) for kind in CONTAINERS):
        failures.append(f"{symbol}: no container has a method `{method}`")
    return failures
