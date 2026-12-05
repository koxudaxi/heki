from typing import TYPE_CHECKING

__lazy_modules__: list[str] = ["textwrap"]
import textwrap

lazy import base64
lazy import json
lazy import csv

if TYPE_CHECKING:
    lazy import queue
else:
    import queue


def _init():
    return base64.b64encode(b"")


def later():
    return csv.reader([]), textwrap.dedent("x"), queue.Queue()


class C:
    json = json.dumps({})


CONFIG = _init()
