"""Generates programs from the premise table (`crates/heki_rules/src/premises.rs`).

For an exact rule with premises P1..Pk (`heki rule --all --output-format json` prints them), a
program keeps every premise established, or all but one: the stripped premise, made false by
construction on an input the program runs. Every other statement of the program is the base
shape, so a report on it is about that one premise:

- with no premise stripped, heki is expected to report the claim exactly (a base program it does
  not report is counted, not a refutation);
- with premise P stripped, an exact report of the rule is a false claim whatever the run shows
  (certification step 1, premise stripping); the runs also check it as usual.

`generate(seed, table)` picks the rule, the premise, and the way to strip it from the seed.
`STRIPS` names, for each rule, the ways this module strips each premise; a premise of the table
that `STRIPS` does not know makes `generate` raise, so a new premise needs its shapes here.
"""

from __future__ import annotations

import json
import random
import re

from generator import CONTROLS, HEKI_TOML, Project, Scenario, _common_import, _module_text, block


def _base_scenario(rng):
    sc = Scenario(rng, 0)
    sc.imports("import contextlib")
    sc.dispatch = None
    return sc


def _raising_guard(sc):
    """A load that raises on some input, inside a `try` whose handler returns."""
    ns = sc.ns
    load, raised = sc.pick(
        [
            ("cfg.value", "ValueError"),
            (f"TABLE_{ns}[key]", "KeyError"),
            ("int(text)", "ValueError"),
            (f"check_{ns}(n)", "ValueError"),
            ("10 // n", "ZeroDivisionError"),
            ("cfg.ping", "ValueError"),
        ]
    )
    return block("try:", [f"v = {load}"]) + block(f"except {raised}:", ["return None"])


# ---------------------------------------------------------------------------------------------
# EFF101, EFF105, EFF102, and EFF103: helpers down to a library call
# ---------------------------------------------------------------------------------------------
EVERY_RETURN_WAYS = ["early", "handler", "suppressed", "loop", "branch"]


def _every_return_strip(sc, call_lines, ways=EVERY_RETURN_WAYS):
    """The call on some paths only: an early return, a handler that returns, a suppressing
    `with`, a loop that may run no time, a branch, or (where `ways` has it) the body of a class
    defined in a branch."""
    way = sc.pick(ways)
    if way == "class-body":
        return block("if flag:", block(f"class {sc.name('Defined')}:", call_lines))
    if way == "early":
        return block("if flag:", ["return None"]) + call_lines
    if way == "handler":
        return _raising_guard(sc) + call_lines
    if way == "suppressed":
        return block(f"with Quiet_{sc.ns}():", ["v = int(text)", *call_lines])
    if way == "loop":
        return block("for _ in range(n):", call_lines)
    return block("if flag:", call_lines)


def _chain(sc, leaf, strip, params, args, prefix="", every_return_ways=EVERY_RETURN_WAYS):
    """Helpers one or two deep down to `leaf` (statements), one of them stripped of "Every
    return" (in one of `every_return_ways`) or "Every implementation"; returns the call of the
    first, from the entry module."""
    depth = sc.rng.randint(1, 2)
    # The entry passes the receiver of a dispatched hop: it is the first hop.
    stripped_level = 0 if strip == "Every implementation" else sc.rng.randrange(depth)
    call = None
    for level in reversed(range(depth)):
        name = sc.name(prefix + "step")
        inner = list(leaf) if call is None else [f"v = {call}"]
        if strip == "Every return" and level == stripped_level:
            inner = _every_return_strip(sc, inner, every_return_ways)
        if strip == "Every implementation" and level == stripped_level:
            name, call = _dispatched_hop(sc, name, inner, params, args)
            continue
        hop = block(f"def {name}({params}):", ["v = None", *inner, "return v"])
        if sc.chance(0.15):
            hop = [f"@{_wrapping_decorator(sc)}", *hop]
        sc.define(hop)
        call = f"{name}({args})"
    return call


def _wrapping_decorator(sc):
    """A decorator whose wrapper calls the function on every path to a return."""
    deco = sc.name("traced")
    inner = block("def inner(*a, **k):", ["value = fn(*a, **k)", "return value"])
    sc.define(block(f"def {deco}(fn):", inner + ["return inner"]))
    return deco


def _dispatched_hop(sc, name, inner, params, args):
    """A hop whose implementations do not all make the next call: a subclass, a union member,
    a protocol's implementer, or a mixin's subclass without it, a cache that skips the body on a
    hit, or a decorator that skips it."""
    way = sc.pick(["subclass", "union", "protocol", "mixin", "cached", "decorated"])
    body = ["v = None", *inner, "return v"]
    quiet = ["return None"]
    if way == "cached":
        sc.imports("import functools")
        sc.define(["@functools.lru_cache(maxsize=None)"] + block(f"def {name}({params}):", body))
        return name, f"{name}({args})"
    if way == "decorated":
        deco = sc.name("skipping")
        sc.define(
            block(
                f"def {deco}(fn):",
                block(
                    "def inner(*a, **k):", block("if a and a[0]:", ["return None"]) + ["return fn(*a, **k)"]
                )
                + ["return inner"],
            )
        )
        sc.define([f"@{deco}"] + block(f"def {name}({params}):", body))
        return name, f"{name}({args})"
    klass, other = sc.name("Impl"), sc.name("Other")
    if way == "subclass":
        sc.define(block(f"class {klass}:", block(f"def run(self, {params}):", body)))
        sc.define(block(f"class {other}({klass}):", block(f"def run(self, {params}):", quiet)))
        receiver = klass
    elif way == "union":
        sc.define(block(f"class {klass}:", block(f"def run(self, {params}):", body)))
        sc.define(block(f"class {other}:", block(f"def run(self, {params}):", quiet)))
        receiver = f"{klass} | {other}"
    elif way == "protocol":
        proto = sc.name("Runner")
        sc.imports("from typing import Protocol")
        sc.define(block(f"class {proto}(Protocol):", block(f"def run(self, {params}):", ["..."])))
        sc.define(block(f"class {klass}:", block(f"def run(self, {params}):", body)))
        sc.define(block(f"class {other}:", block(f"def run(self, {params}):", quiet)))
        receiver = proto
    else:
        mixin = sc.name("Mixin")
        sc.define(block(f"class {mixin}:", block(f"def run(self, {params}):", [f"return self.leaf({args})"])))
        sc.define(block(f"class {klass}({mixin}):", block(f"def leaf(self, {params}):", body)))
        sc.define(block(f"class {other}({mixin}):", block(f"def leaf(self, {params}):", quiet)))
        receiver = mixin
    sc.dispatch = (receiver, [klass, other])
    return name, f"obj.run({args})"


def _waiting_leaf(sc, strip):
    ns = sc.ns
    if strip != "Waits":
        lines, imports = sc.pick(
            [
                (["v = time.sleep(0.01)"], ["import time"]),
                ([f"v = requests.get(URL_{ns})"], ["import requests"]),
                (['v = subprocess.run(["true"], check=False)'], ["import subprocess"]),
                ([f'v = sqlite3.connect(DB_FILE_{ns}).execute("SELECT 1")'], ["import sqlite3"]),
                ([f"v = urllib.request.urlopen(URL_{ns})"], ["import urllib.request"]),
                ([f"v = socket.getaddrinfo(HOST_{ns}, 80)"], ["import socket"]),
            ]
        )
        for imp in imports:
            sc.imports(imp)
        return lines
    const = sc.name("NONE_WAIT")
    lines, imports, consts = sc.pick(
        [
            (["v = time.sleep(0)"], ["import time"], []),
            ([f"v = time.sleep({const})"], ["import time"], [f"{const} = 0"]),
            # The module's constants as its IR computes them: from other constants, and after a
            # star import that cannot rebind them.
            (
                [f"v = time.sleep({const})"],
                ["import time"],
                [f"{const}_BASE = 3", f"{const} = {const}_BASE - 3"],
            ),
            ([f"v = time.sleep({const})"], ["import time", f"from {sc.common} import *"], [f"{const} = 0"]),
            ([f"v = urllib.request.urlopen({const})"], ["import urllib.request"], [f'{const} = "data:,x"']),
            ([f"v = socket.getaddrinfo({const}, 80)"], ["import socket"], [f'{const} = "127.0.0.1"']),
            ([f"v = socket.gethostbyname({const})"], ["import socket"], [f'{const} = "localhost"']),
            (['v = sqlite3.connect(":memory:").execute("SELECT 1")'], ["import sqlite3"], []),
            ([f"Q_{ns}.put(1)", f"v = Q_{ns}.get()"], ["import queue"], [f"Q_{ns} = queue.Queue()"]),
        ]
    )
    for imp in imports:
        sc.imports(imp)
    if consts:
        sc.define(consts)
    return lines


def _handler(sc, strip, call):
    """The entry point: the `async def` making `call`, which a decorator runs on the loop of
    another thread with "On the event loop" stripped."""
    entry = sc.name("handle")
    signature = f"obj: {sc.dispatch[0]}, {sc.params}" if sc.dispatch else sc.params
    handler = block(f"async def {entry}({signature}):", [f"return {call}"])
    if strip == "On the event loop":
        # `child.py` drives the coroutine without a loop: the thread runs one of its own.
        sc.imports("import asyncio")
        sc.imports("import threading")
        loop = sc.pick(["asyncio.run(", "asyncio.new_event_loop().run_until_complete("])
        run = [
            "done = []",
            f"worker = threading.Thread(target=lambda: done.append({loop}fn(*a, **k))))",
            "worker.start()",
            "worker.join()",
            "return done.pop()",
        ]
        elsewhere = sc.name("elsewhere")
        inner = block("async def inner(*a, **k):", run)
        sc.define(block(f"def {elsewhere}(fn):", inner + ["return inner"]))
        handler = [f"@{elsewhere}", *handler]
    sc.define(handler)
    _add_inputs(sc, entry, lambda k: [])


def eff101(sc, strip):
    params = sc.params
    sc.dispatch = None
    leaf = _waiting_leaf(sc, strip)
    _handler(sc, strip, _chain(sc, leaf, strip, params, CONTROLS))


def _file_system_leaf(sc, strip):
    sc.imports("import os")
    if strip == "Touches the file system":
        # No I/O on POSIX: the catalog marks it as a call that can work without the file system.
        return ['v = os.path.isjunction("data_s0.txt")']
    lines, imports = sc.pick(
        [
            (['v = os.path.isfile("data_s0.txt")'], []),
            (['v = os.path.getsize("data_s0.txt")'], []),
            (['v = pathlib.Path("data_s0.txt").read_text()'], ["import pathlib"]),
        ]
    )
    for imp in imports:
        sc.imports(imp)
    return lines


def eff105(sc, strip):
    params = sc.params
    sc.dispatch = None
    leaf = _file_system_leaf(sc, strip)
    _handler(sc, strip, _chain(sc, leaf, strip, params, CONTROLS))


def _add_inputs(sc, entry, extra):
    inputs = []
    for k, controls in enumerate(sc.control_inputs(8)):
        args = [*extra(k), *controls]
        if getattr(sc, "dispatch", None):
            for klass in sc.dispatch[1]:
                inputs.append({"args": [{"$obj": [f"{sc.main_module}:{klass}", [], {}]}, *args]})
        else:
            inputs.append({"args": args})
    sc.entries.append({"module": sc.main_module, "func": entry, "inputs": inputs})


ITEMS = [["1", "2", "3"], ["1", "skip", "2"], ["x", "1"], [], ["4"], ["5", "6"], ["0", "1"], ["7"]]


def eff103(sc, strip):
    params = sc.params
    sc.dispatch = None
    sc.imports("import sqlite3")
    statement = "v = db.fetchone()" if strip == "Sends" else f"v = db.execute(SQL_{sc.ns}, (x, n))"
    call = _chain(
        sc, [statement], strip, f"db: sqlite3.Cursor, x, {params}", f"db, x, {CONTROLS}", prefix="q"
    )
    body = [f"v = {call}"]
    if strip == "Every iteration":
        way = sc.pick(["skip", "handler", "branch"])
        if way == "skip":
            body = block('if x == "skip":', ["continue"]) + body
        elif way == "handler":
            body = block("try:", ["v = int(x)"]) + block("except ValueError:", ["continue"]) + body
        else:
            body = block("if flag:", body)
    origin = sc.pick(["items", "sorted(items)", "list(items)"])
    entry = sc.name("process")
    signature = f"db: sqlite3.Cursor, items: list[str], {params}"
    if sc.dispatch:
        signature = f"db: sqlite3.Cursor, items: list[str], obj: {sc.dispatch[0]}, {params}"
    sc.define(
        block(
            f"def {entry}({signature}):",
            ["v = None", "out = []"]
            + block(f"for x in {origin}:", body + ["out.append(x)"])
            + ["return out"],
        )
    )
    inputs = []
    for k, controls in enumerate(sc.control_inputs(8)):
        base = [{"$cursor": "data.db"}, list(ITEMS[k % len(ITEMS)])]
        if sc.dispatch:
            for klass in sc.dispatch[1]:
                inputs.append(
                    {"args": [*base, {"$obj": [f"{sc.main_module}:{klass}", [], {}]}, *controls], "rows": 1}
                )
        else:
            inputs.append({"args": [*base, *controls], "rows": 1})
    sc.entries.append({"module": sc.main_module, "func": entry, "inputs": inputs})


def eff102(sc, strip):
    params = sc.params
    sc.dispatch = None
    if strip == "Allocates":
        # The caller passes the URL, and every input passes a `data:` URL, which opens nothing.
        sc.imports("import urllib.request")
        statement = "v = urllib.request.urlopen(u)"
    else:
        sc.imports("import requests")
        statement = sc.pick([f"v = requests.get(URL_{sc.ns})", "v = requests.Session()"])
    call = _chain(sc, [statement], strip, f"u, x, {params}", f"u, x, {CONTROLS}", prefix="c")
    body = [f"v = {call}"]
    if strip == "Every iteration":
        way = sc.pick(["skip", "handler", "branch"])
        if way == "skip":
            body = block('if x == "skip":', ["continue"]) + body
        elif way == "handler":
            body = block("try:", ["v = int(x)"]) + block("except ValueError:", ["continue"]) + body
        else:
            body = block("if flag:", body)
    origin = (
        sc.pick(["range(3)", '["1", "2"]'])
        if strip == "Origin"
        else sc.pick(["items", "sorted(items)", "list(items)"])
    )
    entry = sc.name("fetch")
    signature = f"u: str, items: list[str], {params}"
    if sc.dispatch:
        signature = f"u: str, items: list[str], obj: {sc.dispatch[0]}, {params}"
    sc.define(
        block(
            f"def {entry}({signature}):",
            ["v = None", "out = []"]
            + block(f"for x in {origin}:", body + ["out.append(x)"])
            + ["return out"],
        )
    )
    url = "data:,x" if strip == "Allocates" else "http://example.com/u"
    inputs = []
    for k, controls in enumerate(sc.control_inputs(8)):
        base = [url, list(ITEMS[k % len(ITEMS)])]
        if sc.dispatch:
            for klass in sc.dispatch[1]:
                inputs.append({"args": [*base, {"$obj": [f"{sc.main_module}:{klass}", [], {}]}, *controls]})
        else:
            inputs.append({"args": [*base, *controls]})
    sc.entries.append({"module": sc.main_module, "func": entry, "inputs": inputs})


# ---------------------------------------------------------------------------------------------
# DATA101
# ---------------------------------------------------------------------------------------------
def data101(sc, strip):
    sc.imports("import numpy as np")
    update = "acc = np.append(acc, c)"
    if strip == "Reallocates":
        grow = sc.name("grow")
        sc.define(
            block(
                f"def {grow}(arr, c, flag):", block("if flag:", ["return arr"]) + ["return np.append(arr, c)"]
            )
        )
        update = f"acc = {grow}(acc, c, flag)"
    body = [update]
    if strip == "Loop-carried on every path":
        way = sc.pick(["reset", "other"])
        if way == "reset":
            body = body + block('if c == "0":', ["acc = np.array([])"])
        else:
            body = ["acc = np.append(other, c)"]
    if strip == "Every iteration":
        way = sc.pick(["skip", "branch"])
        body = block('if c == "skip":', ["continue"]) + body if way == "skip" else block("if flag:", body)
    origin = sc.pick(["range(3)", '["1", "2"]']) if strip == "Origin" else "items"
    entry = sc.name("build")
    sc.define(
        block(
            f"def {entry}(items: list[str], {sc.params}):",
            ["acc = np.array([])", "other = np.array([])"]
            + block(f"for c in {origin}:", body)
            + ["return acc"],
        )
    )
    _add_inputs(sc, entry, lambda k: [list(ITEMS[k % len(ITEMS)])])


# ---------------------------------------------------------------------------------------------
# MUT101 and MUT111: a write that leaves a cached property stale
# ---------------------------------------------------------------------------------------------
def _kept_value_classes(sc, strip):
    """The classes of a kept-value program: `(holder, builds)`. The holder's `@cached_property`
    `features` reads an attribute (`raw`, a dict it rebinds, or `items`, a list it changes in
    place); its method `replace` writes it, then runs code that keeps the value; `builds` are the
    classes the entry may construct. Each stripped premise is made false by construction on a
    class the entry constructs."""
    sc.imports("import functools")
    holder, quiet = sc.name("Holder"), sc.name("Quiet")
    in_place = sc.chance(0.5 if strip == "Plain write" else 0.3)
    store_runs_code = strip == "Plain write" and not in_place
    if in_place:
        expr = '",".join(self.items)'
        write = ["self.items.append(text)"]
        if strip == "Plain write":
            # A project subclass of `list` whose `append` changes nothing (R2: a value annotated
            # `list` may be one).
            sc.define(block(f"class {quiet}(list):", block("def append(self, item):", ["return None"])))
            init = [f"self.items: list[str] = {quiet}() if flag else []"]
        else:
            init = ["self.items: list[str] = []"]
    else:
        expr = 'self.raw.get("k", "")'
        write = ["self.raw = raw"]
        init = []
    helpers = []
    if strip == "Reads on every path":
        if sc.chance(0.5):
            read = f'return {expr} if self.flag else ""'
        else:
            read = 'return self._look() if self.flag else ""'
            helpers = [""] + block("def _look(self) -> str:", [f"return {expr}"])
    elif strip == "Every implementation":
        read = "return self.hook()"
        helpers = [""] + block("def hook(self) -> str:", [f"return {expr}"])
    elif sc.chance(0.5):
        read = "return self._look()"
        helpers = [""] + block("def _look(self) -> str:", [f"return {expr}"])
    else:
        read = f"return {expr}"
    stored = ["self._raw = raw"] if store_runs_code else ["self.raw = raw"]
    body = block(
        "def __init__(self, raw: dict[str, str], flag: bool) -> None:",
        [*stored, "self.flag = flag", *init],
    )
    if store_runs_code:
        # Storing `raw` runs the property's setter, which stores a copy elsewhere.
        body += [""] + ["@property"] + block("def raw(self) -> dict[str, str]:", ["return self._raw"])
        body += [""] + ["@raw.setter"] + block("def raw(self, value: dict[str, str]) -> None:", ["self._raw = dict(value)"])
    body += [""] + ["@functools.cached_property"] + block("def features(self) -> str:", [read])
    body += helpers
    kept_strip = strip == "Kept to the return"
    params = "self, raw: dict[str, str], text: str" + (", hook" if kept_strip else "")
    after = ["hook(self)"] if kept_strip else []
    body += [""] + block(f"def replace({params}) -> None:", [*write, *after, "return None"])
    sc.define(block(f"class {holder}:", body))
    builds = [holder]
    if strip == "Cached property":
        plain = sc.name("Plain")
        sc.define(block(f"class {plain}({holder}):", ["@property"] + block("def features(self) -> str:", ['return "plain"'])))
        builds.append(plain)
    elif strip == "Every implementation":
        other = sc.name("Other")
        sc.define(block(f"class {other}({holder}):", block("def hook(self) -> str:", ['return "other"'])))
        builds.append(other)
    return holder, builds


def _kept_value_entry(sc, strip, holder, builds, reader=None):
    """The entry of a kept-value program: it constructs one of `builds`, computes the cached
    value, runs the writer, then the reader (`MUT111`) and the property again. With a reader it
    reads the property by a name it builds, so that its own reads are not claims of their own."""
    entry = sc.name("use")
    pick = "cls = builds[n % len(builds)]" if len(builds) > 1 else f"cls = {holder}"
    kept_strip = strip == "Kept to the return"
    args = "other, text, hook" if kept_strip else "other, text"
    prop = '"".join(("feat", "ures"))'
    get = f"getattr(obj, {prop})" if reader is not None else "obj.features"
    lines = [
        f"builds = [{', '.join(builds)}]",
        pick,
        "obj = cls(raw, flag)",
        f"first = {get}",
        f"obj.replace({args})",
    ]
    if reader is not None:
        lines.append(f"seen = {reader}(obj)")
    lines.append(f"return first, {get}")
    extra = "hook, " if kept_strip else ""
    sc.define(block(f"def {entry}(raw, other, {extra}{sc.params}):", lines))
    popper = None
    if kept_strip:
        popper = sc.name("forget")
        sc.define(block(f"def {popper}(obj):", ['obj.__dict__.pop("features", None)']))

    def values(k):
        raw = {"$dict": [["k", ["a", "b", "c"][k % 3]]]}
        other = {"$dict": [["k", ["x", "y"][k % 2]]]}
        out = [raw, other]
        if popper is not None:
            out.append({"$ref": f"{sc.main_module}:{popper}"})
        return out

    _add_inputs(sc, entry, values)


def mut101(sc, strip):
    holder, builds = _kept_value_classes(sc, strip)
    _kept_value_entry(sc, strip, holder, builds)


def mut111(sc, strip):
    shared = None if strip in ("Reads the property", "Runs the writer") else strip
    holder, builds = _kept_value_classes(sc, shared)
    reader = sc.name("check")
    if strip == "Reads the property":
        # The property is read by a name the code does not show.
        sc.define(block(f"def {reader}(obj: {holder}) -> bool:", ['return bool(getattr(obj, "".join(("feat", "ures"))))']))
    elif strip == "Runs the writer":
        sibling = sc.name("Sibling")
        sc.define(block(f"class {sibling}({holder}):", block("def replace(self, raw, text) -> None:", ["return None"])))
        builds = [*builds, sibling]
        sc.define(block(f"def {reader}(obj: {holder}) -> bool:", ['return obj.features.startswith("x")']))
    else:
        sc.define(block(f"def {reader}(obj: {holder}) -> bool:", ['return obj.features.startswith("x")']))
    _kept_value_entry(sc, shared, holder, builds, reader)


# ---------------------------------------------------------------------------------------------
# MUT110 and MUT114
# ---------------------------------------------------------------------------------------------
def mut110(sc, strip):
    sc.imports("from collections.abc import Sequence")
    helper = sc.name("mut")
    change = block("if isinstance(xs, list):", ["xs.append(n)"])
    sc.define(block(f"def {helper}(xs, {sc.params}):", change))
    annotation = "list[int]" if strip == "Read-only parameter" else "Sequence[int]"
    passed = "values"
    if strip == "Passed as itself":
        passed = sc.pick(["list(values)", "values if not flag else list(values)"])
    entry = sc.name("entry")
    sc.define(
        block(
            f"def {entry}(values: {annotation}, {sc.params}):",
            [f"{helper}({passed}, {CONTROLS})", "return len(values)"],
        )
    )
    if strip == "Changed at the line":
        sc.frozen = True

    def value(k):
        if strip == "Changed at the line" and k % 2:
            return [{"$obj": [f"{sc.common}:Frozen_{sc.ns}", [[3, 1, 2]], {}]}]
        return [[3, 1, 2]]

    _add_inputs(sc, entry, value)


def mut114(sc, strip):
    sc.imports("import functools")
    cached = sc.name("table")
    deco = "@functools.lru_cache(maxsize=0)" if strip == "Cached" else "@functools.lru_cache(maxsize=None)"
    params = "" if strip == "Keyed" else "name"
    build = '[name, "id"]'
    annotation = " -> list[str]"
    change = 'result.append("x")'
    if strip == "Container kind":
        # Neither the construction nor an annotation names a builtin container.
        sc.frozen = True
        build = f"Frozen_{sc.ns}({build})"
        annotation = ""
    if strip == "Changed in place":
        # No change in place, or one a project subclass replaces where only the return
        # annotation names the kind (R2 admits the subclass).
        if sc.pick(["rebind", "subclass"]) == "rebind":
            change = 'result = result + ["x"]'
        else:
            sc.frozen = True
            build = f"Frozen_{sc.ns}({build})"
    body = ['name = "fixed"', f"return {build}"] if strip == "Keyed" else [f"return {build}"]
    if strip == "Every implementation":
        _cached_through_a_protocol(sc, deco, annotation, body, change)
        return
    sc.define([deco] + block(f"def {cached}({params}){annotation}:", body))
    call = f"{cached}({'' if strip == 'Keyed' else 'name'})"
    lines = [f"result = {call}"]
    if strip == "Same object":
        lines = [sc.pick([f"result = list({call})", f"result = {call} if not flag else []"])]
    entry = sc.name("use")
    sc.define(block(f"def {entry}(name, {sc.params}):", lines + [change, "return result"]))
    _add_inputs(sc, entry, lambda k: [["a", "b"][k % 2]])


def _cached_through_a_protocol(sc, deco, annotation, body, change):
    """The cached function is the project's one implementation of a protocol's `split`, called on
    a value typed by the protocol; a `str` has the method too, and its `split` hands out a new
    list on every call, so on those inputs the line changes no list a cache keeps."""
    sc.imports("from typing import Protocol")
    proto, klass = sc.name("Splits"), sc.name("Cached")
    sc.define(block(f"class {proto}(Protocol):", block("def split(self, name):", ["..."])))
    sc.define(block(f"class {klass}:", [deco] + block(f"def split(self, name){annotation}:", body)))
    entry = sc.name("use")
    lines = ["result = source.split(name)", change, "return result"]
    sc.define(block(f"def {entry}(name, source: {proto}, {sc.params}):", lines))

    def values(k):
        source = "a,b" if k % 2 else {"$obj": [f"{sc.main_module}:{klass}", [], {}]}
        return [["a", "b"][k % 2], source]

    _add_inputs(sc, entry, values)


def mut115(sc, strip):
    """A copy of a parameter's dict and a change of the list one of its items holds."""
    ns = sc.ns
    main = sc.main_module
    lines = ["result = options.copy()"]
    if strip == "Borrowed original":
        lines.insert(0, 'options = {"bases": [text]}')
    if strip == "Still shared":
        lines += block("if flag:", ['result["bases"] = []'])
    lines += ['result["bases"].append(text)', 'return len(options["bases"])']
    entry = sc.name("copied")
    sc.define(block(f"def {entry}(options: dict[str, list[str]], {sc.params}):", lines))

    def bases(k):
        if strip == "Changed below the copy" and k % 2:
            return {"$obj": [f"{main}:Silent_{ns}", [["a"]], {}]}
        return ["a", "b"][: 1 + k % 2]

    def value(k):
        options = {"$dict": [["bases", bases(k)]]}
        if strip == "Shallow copy" and k % 2:
            return [{"$obj": [f"{main}:Deep_{ns}", [options], {}]}]
        return [options]

    if strip == "Shallow copy":
        sc.define(
            block(f"class Deep_{ns}(dict):", block("def copy(self):", ["return {k: list(v) for k, v in self.items()}"]))
        )
    if strip == "Changed below the copy":
        sc.define(block(f"class Silent_{ns}(list):", block("def append(self, item):", ["return None"])))
    _add_inputs(sc, entry, value)


# ---------------------------------------------------------------------------------------------
# MUT118: an `object()` sentinel an instance holds, tested by identity, deep-copied
# ---------------------------------------------------------------------------------------------
def _sentinel_holder(sc, klass, sentinel, strip):
    """A class whose instances hold `sentinel` in `value` (a dataclass field default, a
    parameter default stored on `self`, or a store in `__init__`); with "Held by the class"
    stripped, one that only has it as its class attribute. Returns the class's source lines and
    whether its constructor takes `value`."""
    if strip == "Held by the class":
        way = sc.pick(["class-attribute", "not-in-init"])
        if way == "class-attribute":
            body = [f"value = {sentinel}"] + block("def __init__(self, name):", ["self.name = name"])
            return block(f"class {klass}:", body), False
        sc.imports("from dataclasses import dataclass, field")
        body = ["name: str", f"value: object = field(default={sentinel}, init=False)"]
        return ["@dataclass"] + block(f"class {klass}:", body), False
    way = sc.pick(["dataclass", "parameter", "store"])
    if way == "dataclass":
        sc.imports("from dataclasses import dataclass")
        return ["@dataclass"] + block(f"class {klass}:", ["name: str", f"value: object = {sentinel}"]), True
    if way == "parameter":
        init = block(f"def __init__(self, name, value={sentinel}):", ["self.name = name", "self.value = value"])
        return block(f"class {klass}:", init), True
    init = block("def __init__(self, name):", ["self.name = name", f"self.value = {sentinel}"])
    return block(f"class {klass}:", init), False


def mut118(sc, strip):
    ns = sc.ns
    sc.imports("import copy")
    sentinel = f"MISSING_{ns}"
    if strip == "Object sentinel":
        if sc.chance(0.5):
            marker = sc.name("Marker")
            keep = block("def __deepcopy__(self, memo):", ["return self"]) + block("def __copy__(self):", ["return self"])
            sc.define(block(f"class {marker}:", keep))
            sc.define([f"{sentinel} = {marker}()"])
        else:
            # Bound twice: no one object the name holds.
            sc.define([f"{sentinel} = object()", f"{sentinel} = object()"])
    else:
        sc.define([f"{sentinel} = object()"])
    klass = sc.name("Spec")
    lines, takes_value = _sentinel_holder(sc, klass, sentinel, strip)
    if strip == "Deep-copied" and sc.chance(0.5):
        # A copy hook of the class keeps the instance, sentinel and all.
        lines = lines + ["    " + line for line in block("def __deepcopy__(self, memo):", ["return self"])]
    sc.define(lines)
    tester = sc.name("given")
    test = f"item.value is not {sentinel}"
    if strip == "Tested by identity":
        if sc.chance(0.5):
            test = f"item.value != {sentinel}"
        else:
            other = sc.name("Other")
            sc.define(block(f"class {other}:", block("def __init__(self):", [f"self.value = {sentinel}"])))
            test = f"other.value is not {sentinel}"
            sc.define(block(f"def {tester}(item: {klass}, other: {other} = {other}()) -> bool:", [f"return {test}"]))
    if not (strip == "Tested by identity" and "other" in test):
        sc.define(block(f"def {tester}(item: {klass}) -> bool:", [f"return {test}"]))
    copied = "copy.deepcopy(item)"
    if strip == "Deep-copied" and not any("__deepcopy__" in line for line in lines):
        copied = "copy.deepcopy(item, {})"
    entry = sc.name("isolated")
    sc.define(
        block(
            f"def {entry}(item: {klass}, {sc.params}):",
            [f"copied = {copied}", f"return {tester}(item), {tester}(copied)"],
        )
    )

    def value(k):
        kwargs = {"value": k} if takes_value and k % 2 else {}
        return [{"$obj": [f"{sc.main_module}:{klass}", [f"n{k}"], kwargs]}]

    _add_inputs(sc, entry, value)


# ---------------------------------------------------------------------------------------------
# MUT119: an in-place change of a new builtin container that nothing else holds
# ---------------------------------------------------------------------------------------------
# Per kind: what makes a new one where it is changed (a display or a builtin maker, of the
# entry's parameters `xs: list[int]`, `opts: dict[str, int]`, and `n`), copies of the annotated
# parameters, one held by the module, and the changes as `(text with {x} for the object, form,
# whether the method returns a value)`. The inputs keep `xs` non-empty and "a" in `opts`, so that
# every change runs without an exception.
MUT119_KINDS = {
    "list": (
        ["[3, 1, 2]", "list(xs)", "sorted(xs)"],
        ["xs.copy()", "xs[:]"],
        "[5, 6]",
        [
            ("{x}.sort()", "method", False),
            ("{x}.reverse()", "method", False),
            ("{x}.append(n)", "method", False),
            ("{x}.extend(xs)", "method", False),
            ("{x}.insert(0, n)", "method", False),
            ("{x}.clear()", "method", False),
            ("{x}.pop()", "method", True),
            ("{x}[0] = n", "store", False),
            ("del {x}[0]", "delete", False),
        ],
    ),
    "dict": (
        ['{"a": 1, "b": 2}', "dict(opts)", "dict(a=1, b=n)"],
        ["opts.copy()"],
        '{"a": 0}',
        [
            ("{x}.update(c=n)", "method", False),
            ("{x}.clear()", "method", False),
            ('{x}.setdefault("c", n)', "method", True),
            ('{x}.pop("a", None)', "method", True),
            ('{x}["c"] = n', "store", False),
            ('del {x}["a"]', "delete", False),
        ],
    ),
    "set": (
        ["{1, 2, 3}", "set(xs)"],
        [],
        "{5, 6}",
        [
            ("{x}.add(n)", "method", False),
            ("{x}.discard(1)", "method", False),
            ("{x}.update(xs)", "method", False),
            ("{x}.clear()", "method", False),
            ("{x}.pop()", "method", True),
        ],
    ),
    "bytearray": (
        ['bytearray(b"abc")', "bytearray(xs)"],
        [],
        'bytearray(b"q")',
        [
            ("{x}.append(65)", "method", False),
            ('{x}.extend(b"z")', "method", False),
            ("{x}.reverse()", "method", False),
            ("{x}.pop()", "method", True),
            ("{x}[0] = 66", "store", False),
            ("del {x}[0]", "delete", False),
        ],
    ),
    "deque": (
        ["collections.deque(xs)", "collections.deque([1, 2])"],
        [],
        "collections.deque([5])",
        [
            ("{x}.append(n)", "method", False),
            ("{x}.appendleft(n)", "method", False),
            ("{x}.extend(xs)", "method", False),
            ("{x}.clear()", "method", False),
            ("{x}.popleft()", "method", True),
            ("{x}[0] = n", "store", False),
            ("del {x}[0]", "delete", False),
        ],
    ),
}
# The builtin maker a module can bind to a function of its own, per kind.
MUT119_MAKERS = {"list": "sorted", "dict": "dict", "set": "set", "bytearray": "bytearray"}
# How each premise is stripped.
MUT119_WAYS = {
    # What makes the object outlives the call: a function stores it first, a getter returns its
    # field, one path returns module state, the parameter's class copies as itself, or the module
    # binds the maker's name to a function returning module state.
    "New object": ["stored", "field", "path", "copy-self", "shadowed"],
    # A name holds the object: bound first, or bound in the changed expression.
    "Unnamed": ["bound", "walrus"],
    # The change does more than its builtin type's: its result is read, the parameter's class
    # replaces the copy and the change, or an augmented item assignment changes the item in place.
    "Changed in place": ["read", "override", "augmented"],
}


def _mut119_owned(made):
    """`made` as a getter computes it from the instance's copies of the parameters."""
    return re.sub(r"\b(xs|opts|n)\b", r"self._\1", made)


def _mut119_made(sc, made, way):
    """Project code making the object: a function (through another one, or not) or the getter of
    a property of an object the entry holds, returning `made`. With "New object" stripped, what
    they return outlives the call: stored first, the getter's field, or module state on one path.
    Returns the statements the entry runs first and the object's expression."""
    ns = sc.ns
    if way == "field" or (way == "stored" and sc.chance(0.5)) or (way is None and sc.chance(0.4)):
        holder, prop = sc.name("Holder"), sc.name("value")
        init = ["self._xs = xs", "self._opts = opts", "self._n = n"]
        if way == "field":
            init.append(f"self._field = {_mut119_owned(made)}")
            getter = ["return self._field"]
        elif way == "stored":
            getter = [f"self._last = {_mut119_owned(made)}", "return self._last"]
        else:
            getter = [f"return {_mut119_owned(made)}"]
        sc.define(
            block(
                f"class {holder}:",
                block("def __init__(self, xs, opts, n):", init) + ["", "@property"] + block(f"def {prop}(self):", getter),
            )
        )
        return [f"holder = {holder}(xs, opts, n)"], f"holder.{prop}"
    make = sc.name("make")
    if way == "stored":
        sc.define([f"KEEP_{ns} = []"])
        body = [f"out = {made}", f"KEEP_{ns}.append(out)", "return out"]
    elif way == "path":
        body = [f"return {made} if n > 1 else SHARED_{ns}"]
    else:
        body = [f"return {made}"]
    sc.define(block(f"def {make}(xs, opts, n):", body))
    if way is None and sc.chance(0.4):
        outer = sc.name("fresh")
        sc.define(block(f"def {outer}(xs, opts, n):", [f"return {make}(xs, opts, n)"]))
        make = outer
    return [], f"{make}(xs, opts, n)"


def mut119(sc, strip):
    ns = sc.ns
    way = sc.pick(MUT119_WAYS[strip]) if strip else None
    if way in ("copy-self", "override", "augmented"):
        kind = sc.pick(["list", "dict"])
    elif way == "shadowed":
        kind = sc.pick(sorted(MUT119_MAKERS))
    else:
        kind = sc.pick(sorted(MUT119_KINDS))
    built, copies, held, changes = MUT119_KINDS[kind]
    if kind == "deque":
        sc.imports("import collections")
    if way in ("path", "shadowed"):
        sc.define([f"SHARED_{ns} = {held}"])
    lines = []
    if way in ("path", "shadowed"):
        # The entry replenishes the module state a previous input may have emptied.
        lines += [f"global SHARED_{ns}", f"SHARED_{ns} = {held}"]
    origin = sc.pick(["built", "built", "project"] + (["copy"] if copies else []))
    if way in ("stored", "field", "path"):
        origin = "project"
    elif way in ("copy-self", "override"):
        origin = "copy"
    elif way == "shadowed":
        origin = "built"
    elif way == "augmented":
        origin = sc.pick(["built", "project"])
    if way == "augmented":
        sc.define([f"ITEMS_{ns} = []"])
        built = [f"[ITEMS_{ns}, 1]" if kind == "list" else f'{{"a": ITEMS_{ns}}}']
    if way == "shadowed":
        built = [b for b in built if b.startswith(MUT119_MAKERS[kind] + "(")]
    if way in ("copy-self", "override"):
        obj = "xs.copy()" if kind == "list" else "opts.copy()"
    elif origin == "copy":
        obj = sc.pick(copies)
    elif origin == "project":
        made_lines, obj = _mut119_made(sc, sc.pick(built), way)
        lines += made_lines
    else:
        obj = sc.pick(built)
    text, form, returns_value = sc.pick(changes)
    if way == "read":
        text, form, returns_value = sc.pick([c for c in changes if c[1] == "method"])
    tail = "return len(xs)"
    if way == "bound":
        lines.append(f"items = {obj}")
        obj, tail = "items", "return len(items)"
    elif way == "walrus":
        obj, tail = f"(items := {obj})", "return len(items)"
    change = text.format(x=obj)
    if way == "augmented":
        change = f"{obj}[{'0' if kind == 'list' else repr('a')}] += [n]"
    elif way == "read":
        change, tail = f"top = {change}" + ("" if returns_value else " or 0"), "return top"
    elif form == "method" and not returns_value and way is None:
        result = sc.pick(["unused", "unused", "bound", "stored"])
        if result == "bound":
            change, tail = f"env = {change}", "return env"
        elif result == "stored":
            lines.append("out = {}")
            change, tail = f"out[key] = {change}", "return out"
    # A loop would run a destructive change twice on a receiver the entry retains.
    retained = way in ("field", "path", "shadowed", "copy-self", "override")
    place = sc.pick(["plain", "plain", "if", "try"] if retained else ["plain", "plain", "if", "for", "try"])
    if place == "if":
        if way in ("walrus", "read"):
            # The change binds the name the tail reads; `flag` may be false.
            lines.append("items = []" if way == "walrus" else "top = 0")
        lines += block("if flag:", [change])
    elif place == "for":
        lines += block("for _ in range(2):", [change])
    elif place == "try":
        lines += block("try:", [change]) + block("except ValueError:", ["return None"])
    else:
        lines.append(change)
    if way in ("copy-self", "override"):
        _mut119_subclass(sc, kind, way, text, form)
    entry = sc.name("lost")
    sc.define(block(f"def {entry}(xs: list[int], opts: dict[str, int], {sc.params}):", lines + [tail]))
    if way == "shadowed":
        # After the entry: its annotations name the builtins.
        sc.define(block(f"def {MUT119_MAKERS[kind]}(*args, **kwargs):", [f"return SHARED_{ns}"]))
    subclass = f"{sc.main_module}:Shared_{ns}" if way in ("copy-self", "override") else None

    def value(k):
        xs = [3, 1, 2][: 1 + k % 3]
        opts = {"$dict": [["a", 1], ["b", k]]}
        if subclass is not None and k % 2:
            if kind == "list":
                xs = {"$obj": [subclass, [xs], {}]}
            else:
                opts = {"$obj": [subclass, [opts], {}]}
        return [xs, opts]

    _add_inputs(sc, entry, value)


def _mut119_subclass(sc, kind, way, text, form):
    """A project subclass of the copied parameter's type, which the odd inputs pass: its copy is
    the object itself ("New object" stripped), or a new one whose change the subclass replaces
    ("Changed in place" stripped)."""
    ns = sc.ns
    klass = f"Shared_{ns}"
    if way == "copy-self":
        body = block("def copy(self):", ["return self"])
    else:
        sc.define([f"LOG_{ns} = []"])
        member = {"store": "__setitem__", "delete": "__delitem__"}.get(form) or text[4:].split("(")[0]
        body = block("def copy(self):", [f"return {klass}(self)"]) + [""]
        body += block(
            f"def {member}(self, *args, **kwargs):",
            [f'LOG_{ns}.append("{member}")', f"return super().{member}(*args, **kwargs)"],
        )
    sc.define(block(f"class {klass}({kind}):", body))


# ---------------------------------------------------------------------------------------------
# The proven OPT tier: one pattern per rule, and the contexts that keep or break each premise
# ---------------------------------------------------------------------------------------------
# rule: (construction, statement in the loop, the loop, what the function returns, a change in
# the loop that makes the rewrite change what the program does)
OPT_PATTERNS = {
    "OPT101": ("x = []", "x = x + [i]", "for i in items:", "len(x)", None),
    "OPT102": ("x = {}", "x = {**x, repr(i): n}", "for i in items:", "len(x)", None),
    "OPT103": ("x = ()", "x = x + (i,)", "for i in items:", "len(x)", None),
    "OPT110": (
        "x = list(range(n * 7))",
        "hits += 1 if len(str(i)) in x else 0",
        "for i in items:",
        "hits",
        "x.append(len(str(i)) + 1)",
    ),
    "OPT111": (
        "x = []",
        "k = len(str(i))\nif k not in x:\n    x.append(k)",
        "for i in items:",
        "len(x)",
        "x.clear()",
    ),
    "OPT120": ("x = list(items)", "hits += x.pop(0)", "while x:", "hits", None),
    "OPT121": ("x = []", "x.insert(0, i)", "for i in items:", "len(x)", None),
    "OPT130": (
        "x = list(range(n * 7))",
        "hits += 1 if len(str(i)) in set(x) else 0",
        "for i in items:",
        "hits",
        "x.append(len(str(i)) + 1)",
    ),
}
# The rewrite of the accumulations changes the list in place, so an alias made before the loop
# sees it change; a deque's text differs from the list's.
OPT_UNSAFE_RESULT = {
    "OPT101": ["y = x", "(x, y)"],
    "OPT102": ["y = x", "(x, y)"],
    "OPT103": ["y = x", "(x, y)"],
    "OPT120": [None, 'f"{hits} {x}"'],
    "OPT121": [None, "(len(x), str(x))"],
}


def opt(sc, strip, rule):
    construction, statement, loop, result, unsafe_change = OPT_PATTERNS[rule]
    stmt = statement.split("\n")
    init = "x = seed" if strip == "Builtin type by construction" else construction
    if strip == "Builtin type by construction" and rule == "OPT130":
        # The constructor's call is the value: a project function named like the builtin builds
        # nothing (what a builtin constructor builds the container from is an obligation of the
        # rewrite, not this premise).
        init = construction
        sc.define(block("def set(values):", ["return values"]))
    before = []
    body = list(stmt)
    if strip == "Loop-carried":
        # The result no longer feeds the next iteration: it goes to another name.
        body = [statement.replace("x = ", "y = ", 1)]
        result = "(len(x), len(y) if items else 0)"
    if strip == "Rewrite proven safe":
        if unsafe_change is not None:
            body = body + block("if i == 2:", [unsafe_change])
        else:
            alias, result = OPT_UNSAFE_RESULT[rule]
            before = [alias] if alias else []
    lines = [init, "hits = 0", *before]
    if strip == "In a loop":
        lines += [line.replace("i)", "n)").replace("(i", "(n").replace(" i]", " n]") for line in stmt]
    else:
        lines += block(loop, body + (["i = len(x)"] if loop == "while x:" else []))
    entry = sc.name("opt")
    sc.define(block(f"def {entry}(items, other, seed, {sc.params}):", lines + [f"return {result}"]))
    _add_inputs(
        sc,
        entry,
        lambda k: [[1, 2, 2, 3][: k % 4 + 1], [1, 2, 5], [7] if rule != "OPT102" else {"$dict": [["a", 1]]}],
    )


def _opt_builder(rule):
    def build(sc, strip):
        opt(sc, strip, rule)

    return build


# ---------------------------------------------------------------------------------------------
# OPT113
# ---------------------------------------------------------------------------------------------
def opt113(sc, strip):
    sc.imports("from dataclasses import dataclass")
    left, right = sc.name("Left"), sc.name("Right")
    sc.define(["@dataclass"] + block(f"class {left}:", ["key: int", "other: int = 0"]))
    make = right
    if strip == "Equality of keys":
        way = sc.pick(["property", "mixin", "getattr"])
        if way == "property":
            sc.define(
                ["@dataclass"]
                + block(
                    f"class {right}:",
                    ["raw: int", "payload: int = 0", ""]
                    + ["@property"]
                    + block("def key(self):", ["return self.raw"]),
                )
            )
        elif way == "getattr":
            sc.define(
                ["@dataclass"]
                + block(
                    f"class {right}:",
                    ["raw: int", "payload: int = 0", ""]
                    + block("def __getattr__(self, name):", ["return self.raw"]),
                )
            )
        else:
            mixin, mixed = sc.name("KeyMixin"), sc.name("Mixed")
            sc.define(["@dataclass"] + block(f"class {right}:", ["key: int", "payload: int = 0"]))
            # A setter, so that the dataclass initializer of the class it is mixed into can store
            # the key; reading it still runs the getter.
            sc.define(
                block(
                    f"class {mixin}:",
                    ["@property"]
                    + block("def key(self):", ["return self._key + 0"])
                    + ["", "@key.setter"]
                    + block("def key(self, value):", ["self._key = value"]),
                )
            )
            sc.define(block(f"class {mixed}({mixin}, {right}):", ["pass"]))
            make = mixed
    else:
        sc.define(["@dataclass"] + block(f"class {right}:", ["key: int", "payload: int = 0"]))
    inner_iter = "rights"
    if strip == "Steps through inputs":
        load = sc.name("load")
        sc.define(block(f"def {load}(rows):", ["return list(rows)"]))
        inner_iter = f"{load}(rights)"
    test = "a.key == b.key"
    inner = block(f"if {test}:", ["out.append((a.other, b.payload))"])
    outer_pre = []
    if strip == "Idle on a mismatch":
        way = sc.pick(["before", "else", "and"])
        if way == "before":
            inner = ["seen += 1"] + inner
        elif way == "else":
            inner = inner + block("else:", ["seen += 1"])
        else:
            inner = block(f"if flag and {test}:", ["out.append((a.other, b.payload))"])
    if strip == "Same collection, same keys":
        way = sc.pick(["grow", "rekey"])
        if way == "grow":
            outer_pre = block("if flag and rights:", ["rights.append(rights[0])"])
        else:
            inner = block(f"if {test}:", ["out.append((a.other, b.payload))", "b.key = -1"])
    body = (
        ["out = []", "seen = 0"]
        + block("for a in lefts:", outer_pre + block(f"for b in {inner_iter}:", inner))
        + ["return (len(out), seen)"]
    )
    entry = sc.name("join")
    sc.define(block(f"def {entry}(lefts: list[{left}], rights: list[{right}], {sc.params}):", body))
    shapes = [([1, 2, 3], [2, 3, 4]), ([5], [1, 2]), ([1, 1], [1, 2, 1]), ([3, 4], [4, 9])]

    def lists(k):
        lk, rk = shapes[k % len(shapes)]
        return [
            [{"$obj": [f"{sc.main_module}:{left}", [x], {}]} for x in lk],
            [{"$obj": [f"{sc.main_module}:{make}", [x, x * 10], {}]} for x in rk],
        ]

    _add_inputs(sc, entry, lists)


# ---------------------------------------------------------------------------------------------
# EFF109: a lock the entry holds, taken again through helpers
# ---------------------------------------------------------------------------------------------
def _holding(lock, body, way, awaits=False):
    """`body` with `lock` held: in a `with`, or between `acquire()` and a `release()` in
    `finally`."""
    if way == "with":
        return block(f"{'async ' if awaits else ''}with {lock}:", body)
    acquire = f"{'await ' if awaits else ''}{lock}.acquire()"
    return [acquire] + block("try:", body) + block("finally:", [f"{lock}.release()"])


def _held_strip(sc, lock, body, signature, args):
    """The entry's statements, with `lock` not held at the call on some input: taken on one
    path, given back before the call, given back by a helper (a handoff), or held by a generator
    making the call, which the entry has a helper of another module give back while the
    generator is suspended."""
    way = sc.pick(["one-path", "released", "helper", "suspended"])
    if way == "suspended":
        rows = sc.name("rows")
        call = body[0].removeprefix("return ")
        given_back = block("finally:", block(f"if {lock}.locked():", [f"{lock}.release()"]))
        holding = [f"{lock}.acquire()"] + block("try:", ["yield None", f"yield {call}"]) + given_back
        sc.define(block(f"def {rows}({signature}):", holding))
        give = sc.name("give_back")
        sc.define(block(f"def {give}(lock):", ["lock.release()"]), helper=True)
        resume = block("if flag:", [f"{sc.ref(give, False, True)}({lock})"])
        return [f"rows = {rows}({args})", "next(rows)", *resume, "return next(rows)"]
    if way == "one-path":
        release = block("if flag:", [f"{lock}.release()"])
        return block("if flag:", [f"{lock}.acquire()"]) + block("try:", body) + block("finally:", release)
    if way == "released":
        inner = [f"{lock}.release()"] + block("try:", body) + block("finally:", [f"{lock}.acquire()"])
        return block(f"with {lock}:", inner)
    unlock = sc.name("unlock")
    sc.define(block(f"def {unlock}():", [f"{lock}.release()"]))
    return [f"{lock}.acquire()", f"{unlock}()", *body]


def _reentrant_lock(sc):
    """A project class derived from `asyncio.Lock` that takes it again without waiting."""
    klass = sc.name("Reentrant")
    sc.define(
        block(
            f"class {klass}(asyncio.Lock):",
            ["depth = 0", ""]
            + block(
                "async def acquire(self):",
                ["self.depth += 1"] + block("if self.depth > 1:", ["return True"]) + ["return await super().acquire()"],
            )
            + [""]
            + block(
                "def release(self):",
                ["self.depth -= 1"] + block("if self.depth == 0:", ["super().release()"]),
            ),
        )
    )
    return klass


def _eff109_async(sc, strip, lock, way):
    """Coroutines one or two deep under the entry; with Non-reentrant stripped, the lock is of a
    project class derived from `asyncio.Lock`."""
    sc.imports("import asyncio")
    made = f"{_reentrant_lock(sc)}()" if strip == "Non-reentrant" else "asyncio.Lock()"
    sc.define([f"{lock}: asyncio.Lock = {made}"])
    call = None
    for _ in range(sc.rng.randint(1, 2)):
        name = sc.name("astep")
        inner = _holding(lock, ["v = 1"], sc.pick(["with", "acquire"]), True) if call is None else [f"v = await {call}"]
        sc.define(block(f"async def {name}({sc.params}):", ["v = None", *inner, "return v"]))
        call = f"{name}({CONTROLS})"
    entry = sc.name("handle")
    sc.define(block(f"async def {entry}({sc.params}):", _holding(lock, [f"return await {call}"], way, True)))
    _add_inputs(sc, entry, lambda k: [])


def eff109(sc, strip):
    sc.dispatch = None
    ns = sc.ns
    way = sc.pick(["with", "acquire"])
    if strip == "Non-reentrant" or (strip is None and sc.chance(0.3)):
        _eff109_async(sc, strip, f"LOCK_{ns}", way)
        return
    sc.imports("import threading")
    same_lock_way = sc.pick(["rebound", "argument"]) if strip == "Same lock" else None
    # The lock is a module global, or an attribute of the entry's parameter that the entry
    # passes on to the helpers (with Same lock stripped: another object's).
    by_argument = same_lock_way == "argument" or (strip in (None, "Every return") and sc.chance(0.4))
    params, args = sc.params, CONTROLS
    if by_argument:
        klass = sc.name("Store")
        sc.define(block(f"class {klass}:", block("def __init__(self):", ["self.lock = threading.Lock()"])))
        lock, taken = "obj.lock", "box.lock"
        params, args = f"box: {klass}, {params}", f"box, {args}"
    else:
        lock = taken = f"LOCK_{ns}"
        sc.define([f"{lock} = threading.Lock()"])
    leaf = _holding(taken, ["v = 1"], sc.pick(["with", "acquire"]))
    if same_lock_way == "rebound":
        leaf = [f"global {lock}", f"{lock} = threading.Lock()", *leaf]
    ways = [*EVERY_RETURN_WAYS, "class-body"]
    call = _chain(sc, leaf, strip, params, args, prefix="lock", every_return_ways=ways)
    if by_argument:
        passed = "obj"
        if same_lock_way == "argument":
            passed = sc.name("OTHER")
            sc.define([f"{passed} = {klass}()"])
        call = call.replace("(box, ", f"({passed}, ", 1)
        sc.dispatch = (klass, [klass])
    body = [f"return {call}"]
    entry = sc.name("handle")
    signature, entry_args = sc.params, CONTROLS
    if sc.dispatch:
        signature, entry_args = f"obj: {sc.dispatch[0]}, {sc.params}", f"obj, {CONTROLS}"
    if strip == "Held":
        lines = _held_strip(sc, lock, body, signature, entry_args)
    else:
        lines = _holding(lock, body, way)
    sc.define(block(f"def {entry}({signature}):", lines))
    _add_inputs(sc, entry, lambda k: [])


# ---------------------------------------------------------------------------------------------
# EFF116: a generator nothing iterates
# ---------------------------------------------------------------------------------------------
def _generator_function(sc, strip, body):
    """A generator function with `body` and the call of it, from the entry: a module function
    or a method of the entry's receiver; with Generator function stripped, a name bound to a
    plain definition too (the one the run binds), or a decorator that iterates the generator."""
    params = sc.params
    name = sc.name("rows")
    defs = block(f"def {name}({params}):", body)
    if strip == "Generator function":
        way = sc.pick(["bound-twice", "decorated"])
        if way == "bound-twice":
            sc.imports("import os")
            plain = block(f"def {name}({params}):", [line for line in body if not line.startswith("yield")])
            sc.define(block(f"if not os.environ.get(\"HEKI_ORACLE_{sc.ns}\"):", plain) + block("else:", defs))
            return f"{name}({CONTROLS})"
        deco = sc.name("drains")
        sc.define(block(f"def {deco}(fn):", block("def inner(*a, **k):", ["return list(fn(*a, **k))"]) + ["return inner"]))
        sc.define([f"@{deco}"] + defs)
        return f"{name}({CONTROLS})"
    if sc.chance(0.5):
        sc.define(defs)
        return f"{name}({CONTROLS})"
    klass = sc.name("Rows")
    sc.define(block(f"class {klass}:", block(f"def rows(self, {params}):", body)))
    sc.dispatch = (klass, [klass])
    return f"obj.rows({CONTROLS})"


def _generator_dispatch(sc, body):
    """A method call whose implementations are not all generator functions: a subclass, a
    union member, or a protocol's implementer with a plain method."""
    params = sc.params
    klass, other = sc.name("Impl"), sc.name("Other")
    plain = [line for line in body if not line.startswith("yield")]
    way = sc.pick(["subclass", "union", "protocol"])
    sc.define(block(f"class {klass}:", block(f"def run(self, {params}):", body)))
    base = f"({klass})" if way == "subclass" else ""
    sc.define(block(f"class {other}{base}:", block(f"def run(self, {params}):", plain)))
    receiver = klass if way == "subclass" else f"{klass} | {other}"
    if way == "protocol":
        receiver = sc.name("Runner")
        sc.imports("from typing import Protocol")
        sc.define(block(f"class {receiver}(Protocol):", block(f"def run(self, {params}):", ["..."])))
    sc.dispatch = (receiver, [klass, other])
    return f"obj.run({CONTROLS})"


def _unread_generator(sc, call):
    """The call's generator, never iterated: a statement, or read only by a truth test."""
    return sc.pick(
        [
            [call],
            block(f"if not {call}:", ["return 1"]),
            [f"bool({call})"],
            block(f"while {call}:", ["break"]),
            [f"assert {call}"],
        ]
    )


def _iterated_generator(sc, call):
    """The call's generator, iterated: by a loop, a builtin, `next()` on a name, the caller
    (returned), or a delegating generator."""
    return sc.pick(
        [
            block(f"for _ in {call}:", ["pass"]),
            [f"list({call})"],
            [f"rows = {call}", "next(rows, None)"],
            [f"return {call}"],
            [f"yield from {call}"],
        ]
    )


def eff116(sc, strip):
    sc.dispatch = None
    log = f"LOG_{sc.ns}"
    sc.define([f"{log} = []"])
    body = [f"{log}.append(n)", "yield flag"]
    if strip == "Every implementation":
        call = _generator_dispatch(sc, body)
    else:
        call = _generator_function(sc, strip, body)
    uses = _iterated_generator(sc, call) if strip == "Never iterated" else _unread_generator(sc, call)
    entry = sc.name("handle")
    signature = sc.params
    if sc.dispatch:
        signature = f"obj: {sc.dispatch[0]}, {sc.params}"
    sc.define(block(f"def {entry}({signature}):", [*uses, "return None"]))
    _add_inputs(sc, entry, lambda k: [])


# ---------------------------------------------------------------------------------------------
# MUT106: an iterator passed over twice, from the entry
# ---------------------------------------------------------------------------------------------
def _starts_again(sc):
    """A class whose instances give items again after each end, as a file does after `seek(0)`."""
    klass = sc.name("Again")
    step = ["self.at += 1", *block("if self.at % 3 == 0:", ["raise StopIteration"]), "return self.at"]
    sc.define(
        block(
            f"class {klass}:",
            block("def __init__(self):", ["self.at = 0"])
            + block("def __iter__(self):", ["return self"])
            + block("def __next__(self):", step),
        )
    )
    return klass


def _stops_as_text(sc):
    """A class whose instances raise `StopIteration` where `str`, `bool` or `==` calls a method of
    them."""
    klass = sc.name("Stops")
    stop = ["raise StopIteration"]
    methods = ["__str__(self)", "__bool__(self)", "__eq__(self, other)"]
    sc.define(block(f"class {klass}:", [line for m in methods for line in block(f"def {m}:", stop)]))
    return klass


def _made_iterator(sc, strip):
    """The expression making the iterator, and the annotation and value of the entry's `items`."""
    given = [3, 1, 2]
    if strip == "Single-pass":
        klass = _starts_again(sc)
        made = {"$obj": [f"{sc.main_module}:{klass}", [], {}]}
        way = sc.pick(["annotated", "wrapped", "subclass", "itself", "item", "called", "compared"])
        if way == "item":
            return f"{sc.pick(['map(str', 'filter(None'])}, [{_stops_as_text(sc)}(), 5])", "list[int]", given
        if way == "called":
            return f"iter({klass}(), *())", "list[int]", given
        if way == "compared":
            return f"iter(iter([{_stops_as_text(sc)}(), 5]).__next__, None)", "list[int]", given
        if way == "annotated":
            sc.imports("from collections.abc import Iterator")
            return "items", "Iterator[int]", made
        if way == "wrapped":
            sc.imports("from collections.abc import Iterable")
            wrapped = sc.pick(["map(str, items)", "enumerate(items)", "zip(items)", "iter(items)", "filter(None, items)"])
            return wrapped, "Iterable[int]", made
        if way == "itself":
            return f"map(str, {klass}())", "list[int]", given
        own = sc.name("Own")
        sc.define(block(f"class {own}(list):", block("def __iter__(self):", [f"return {klass}()"])))
        return "iter(items)", "list[int]", {"$obj": [f"{sc.main_module}:{own}", [given], {}]}
    if strip == "Every implementation":
        sc.imports("from collections.abc import Iterator")
        klass, again, other = sc.name("Impl"), _starts_again(sc), sc.name("Other")
        sc.define(block(f"class {klass}:", block("def rows(self) -> Iterator[int]:", ["yield 1"])))
        sc.define(block(f"class {other}({klass}):", block("def rows(self):", [f"return {again}()"])))
        return "items.rows()", klass, {"$obj": [f"{sc.main_module}:{other}", [], {}]}
    if sc.chance(0.3):
        rows = sc.name("rows")
        sc.define(block(f"def {rows}(xs):", block("for x in xs:", ["yield x"])))
        return f"{rows}(items)", "list[int]", given
    made = ["(x for x in items)", "iter(items)", "map(str, range(4))", "filter(None, range(4))", "enumerate(items)"]
    made += ["reversed(items)", "zip(items, range(2))", "zip(items, strict=True)", "enumerate(items, 1)"]
    return sc.pick(made), "list[int]", given


def _first_pass(sc, strip):
    """The statements of the first pass."""
    whole = sc.pick(
        [
            block("for x in it:", ["out.append(x)"]),
            ["out.append(list(it))"],
            ["out.append([1 for _ in it])"],
            ["out.append(sorted(it, key=str))"],
            ["out.append(set(enumerate(it)))"],
            ["out.append(frozenset(it))"],
            ["out.append(max(it, key=str))"],
            ["out.append(tuple(zip(it)))"],
            ["out.extend(it)"],
        ]
    )
    if strip == "Full first pass":
        way = sc.pick(["break", "none", "stops", "shortest", "found", "item", "closed"])
        if way == "found":
            return ["it = iter([3, 1, 2])", "out.append({3}.intersection(it))"]
        if way == "item":
            return [f"it = iter([{_stops_as_text(sc)}(), 5])", "out.append(list(map(str, it)))"]
        if way == "closed":
            return ["g = (x for x in it)", "g.close()", "out.append(list(g))"]
        if way == "break":
            return block("for x in it:", ["break"])
        if way == "none":
            sc.imports("import heapq")
            return ["out.append(heapq.nlargest(0, it))"]
        if way == "stops":
            stops = sc.name("stops")
            sc.define(block(f"def {stops}(x):", ["raise StopIteration"]))
            return [f"out.append(list(map({stops}, it)))"]
        return ["out.append(list(zip([], it)))"]
    if strip == "On every path":
        way = sc.pick(["branch", "loop", "handler", "helper", "returned"])
        if way == "returned":
            return block("try:", ["values = []"]) + block("except Exception:", [*whole, "return 0"])
        if way == "branch":
            return block("if flag:", whole)
        if way == "loop":
            return block("for _ in range(n):", [*whole, "break"])
        if way == "handler":
            return block("try:", block("for x in it:", ["int(text)"])) + block("except ValueError:", ["pass"])
        may = sc.name("may")
        sc.define(block(f"def {may}(it, flag):", block("if flag:", block("for _ in it:", ["pass"]))))
        return [f"{may}(it, flag)"]
    return whole


def mut106(sc, strip):
    sc.dispatch = None
    made, annotation, value = _made_iterator(sc, strip)
    second = "it"
    if strip == "Nothing else taken":
        sc.imports("import itertools")
        others = ["itertools.chain(it, [n])", "itertools.zip_longest(it, [n])", "list(itertools.chain([n], it))"]
        second = sc.pick([*others, "{4}.union(it)", "dict(it, key=4)", "sum(it, start=[4])"])
    elif sc.chance(0.4):
        alone = ["list(it)", "enumerate(it, 1)", "enumerate(it, start=1)", "sorted(it, key=str)"]
        second = sc.pick([*alone, "tuple(it)", "frozenset(it)", "zip(it)"])
    again = block(f"for y in {second}:", ["out.append(y)"])
    repeats = strip == "Every iteration" or (strip in (None, "Single-pass") and sc.chance(0.4))
    if repeats:
        skip = []
        if strip == "Every iteration":
            skip = block(sc.pick(["if k == 0:", "if flag or k == 0:"]), ["continue"])
        body = block("for k in range(3):", skip + again)
        if strip is None and sc.chance(0.4):
            body = block("for _ in range(2):", [f"it = {made}", *body])
    elif strip == "On every path" and sc.chance(0.2):
        bound = block("try:", block("if flag:", ["it = iter([3])", "return 0"]))
        body = _first_pass(sc, None) + bound + block("finally:", again)
    elif strip == "On every path" and sc.chance(0.2):
        body = block("try:", block("for x in it:", ["int(text)"])) + block("finally:", again)
    else:
        body = _first_pass(sc, strip) + again
    entry = sc.name("report")
    sc.define(block(f"def {entry}(items: {annotation}, {sc.params}):", [f"it = {made}", "out = []", *body, "return len(out)"]))
    _add_inputs(sc, entry, lambda k: [value])


# ---------------------------------------------------------------------------------------------
# IMP102, IMP104, IMP201 and IMP302: whole projects, run by an import in a fresh interpreter (`import_runs.py`)
# ---------------------------------------------------------------------------------------------
class ImportProgram:
    """The files of a program of an import rule and the run that shows its claim. The run
    imports `entry` in a fresh interpreter: with `roots` (directories of the project) first on
    `sys.path`, or, with `roots` None, from the wheel the project builds (which installs the
    files below the source root `source_root`) with the files `installs` beside it, stand-ins for
    the distributions installed with it, or not at all when the project builds no
    distribution. `fails_at` is where that import raises as the program is built (`[path,
    line]`, the path relative to the project or to the installed files), None when it
    completes."""

    def __init__(self, files, entry, roots=None, fails_at=None, source_root="", builds=False, installs=None):
        self.files = files
        self.entry = entry
        self.roots = roots
        self.fails_at = fails_at
        self.source_root = source_root
        self.builds = builds
        self.installs = installs or {}

    def run(self):
        prefix = f"{self.source_root}/" if self.source_root else ""
        modules = sorted(
            {
                path.removeprefix(prefix).removesuffix(".py").replace("/", ".").removesuffix(".__init__")
                for path in self.files
                if path.endswith(".py")
            }
        )
        return {
            "entry": self.entry,
            "roots": self.roots,
            "fails_at": self.fails_at,
            "source_root": self.source_root,
            "builds": self.builds,
            "installs": self.installs,
            "project_modules": modules,
        }


def _module(*chunks):
    """Module text: `chunks` (lists of lines) apart by two blank lines."""
    return "\n\n\n".join("\n".join(c) for c in chunks if c) + "\n"


def _line_of(text, statement):
    """The line of `text` holding `statement`, indented or not."""
    return next(i for i, line in enumerate(text.splitlines(), 1) if line.strip() == statement)


def _project_table(name, build=None):
    """A `pyproject.toml` naming the project `name`, with the `[build-system]` table `build` gives
    (requirement, backend)."""
    table = ""
    if build:
        table = f'[build-system]\nrequires = ["{build[0]}"]\nbuild-backend = "{build[1]}"\n\n'
    return table + f'[project]\nname = "{name}"\nversion = "0"\ndescription = "A generated project."\n'


# The ways `imp102` strips each premise of its claim. Each makes the premise false: the import
# of the module named first completes (an import system table, a binding, a handler, or a load
# heki does not follow), except for "Installed names" and "Spelled names", whose run under
# heki's names still fails: those premises say whether a run names the modules as heki does,
# which no run under heki's names shows. "Installed names" is stripped in a distribution,
# "Spelled names" in an application (a project without packaging metadata).
IMP102_WAYS = {
    "Chain": ["in-function", "on-branch", "failing-in-function"],
    "Plain run": [
        "package-hook",
        "package-globals",
        "package-store",
        "package-first",
        "package-first-checked",
        "package-renamed",
        "package-name",
        "own-name",
        "hook",
        "hook-for-checkers",
        "path-probe",
        "alias-of-hooked",
        "star-all",
        "star-while-paused",
        "by-name",
        "fromlist",
        "function-fromlist",
        "lazy",
        "unseen",
        "unseen-handled",
        "unseen-bound",
        "mangled",
        "renamed-flag",
        "translated",
        "handler-test",
        "unseen-namespace",
        "second-root",
    ],
    "Not loaded before": ["package-branch"],
    "No ImportError handler": ["at-statement", "on-chain", "suppress", "exception"],
    "Not a submodule": ["submodule", "dunder", "directory", "data-directory"],
    "Not bound yet": ["defined-first", "branch-bound", "star", "getattr", "globals", "global-function"],
    "Not bound elsewhere": ["attribute", "setattr"],
    "Nothing else loads the cycle": ["loader-function", "decorator"],
    "Installed names": ["example-tree", "unnamed", "left-out"],
    "Spelled names": ["relative-only", "test-module", "short-name", "second-directory"],
    "No dynamic loading": ["sys-modules", "sys-modules-update"],
}


def _hop(rng, pkg, target, relative, absolute_only=False):
    """An import of the module `target` of the package `pkg` that loads it: its helper, the
    module, or the module from its package, by an absolute or a relative name. With `relative`
    None, by a relative name only (an `import` statement has none, so it imports the helper)."""
    form = "from-name" if absolute_only else rng.choice(["from-name", "import", "from-package"])
    if relative is None:
        relative = True
        form = "from-name" if form == "import" else form
    if form == "import":
        return f"import {pkg}.{target}"
    if form == "from-package":
        return f"from . import {target}" if relative else f"from {pkg} import {target}"
    return f"from .{target} import helper_{target}" if relative else f"from {pkg}.{target} import helper_{target}"


def imp102(rng, strip):
    """A ring of two or three modules of a package, each importing the next while it loads:
    importing the first one first fails where the last one imports the first one's helper, which
    it has not bound yet. The others bind their helper before their import, so importing them
    first completes. The project is a distribution, or an application without packaging
    metadata, whose own absolute imports name the package."""
    way = rng.choice(IMP102_WAYS[strip]) if strip else None
    size = rng.choice([2, 3])
    names = [f"m{i}" for i in range(size)]
    if way == "own-name":
        # Python binds the name on every module, so taking it from the package loads no submodule.
        names[1] = "__name__"
    head, last = names[0], names[-1]
    pkg = rng.choice(["app", "app", "app.core"])
    src = "src" if rng.random() < 0.3 else ""
    project = "app"
    application = strip == "Spelled names" or (strip != "Installed names" and rng.random() < 0.4)
    if way == "example-tree":
        pkg, src = "examples.demo", ""
    elif way == "unnamed":
        project, src = "toolkit", ""
    elif way == "left-out":
        pkg = "app.core"
    elif way == "test-module":
        pkg = "tests"
    elif way == "second-directory":
        pkg = "lib.app"
    if application:
        src = ""
    if way == "second-root":
        src = "src"
    base = "/".join(filter(None, [src, *pkg.split(".")]))
    files = {}
    if not application:
        files["pyproject.toml"] = _project_table(project, ("setuptools>=61", "setuptools.build_meta") if rng.random() < 0.5 else None)
    if way == "left-out":
        # The settings name the package, not the subpackage the ring is in.
        files["pyproject.toml"] += '\n[tool.setuptools]\npackages = ["app"]\n'
    for depth in range(1, len(pkg.split(".")) + 1):
        package = "/".join(filter(None, [src, *pkg.split(".")[:depth]]))
        files[f"{package}/__init__.py"] = ""
    init = f"{base}/__init__.py"
    relative = {name: rng.random() < 0.3 for name in names}
    if way == "relative-only":
        # No import of the project names the package: every import of the ring is relative
        # (`None`: never `import pkg.m`), and no script imports it.
        relative = dict.fromkeys(names, None)
    elif application and rng.random() < 0.5:
        # A script at the root names the package, whatever the ring spells.
        files["main.py"] = _module([f"from {pkg} import {head}"])
    elif application and all(relative.values()):
        relative[last] = False
    # The import the first module is paused at: absolute in a package `__init__.py`, whose
    # relative names are its own.
    in_package = way in ("submodule", "directory", "data-directory")
    paused = _hop(rng, pkg, names[1], relative[head] and not in_package, absolute_only=in_package)
    if way in ("package-hook", "package-globals", "package-store", "package-first", "package-first-checked", "package-name", "own-name"):
        # The package gives another object of the submodule's name, which then does not load.
        paused = f"from {'.' if relative[head] else pkg} import {names[1]}"
    elif way == "package-renamed":
        paused = f"from .{names[1]} import helper_{names[1]}"
    failing = f"from {'.' if relative[last] is not False else pkg + '.'}{head} import helper_{head}"
    helper = [f"def helper_{head}():", "    return 0"]
    head_chunks = []
    imports = []
    if way in ("in-function", "on-branch"):
        imports.append("import os")
        header = "def load():" if way == "in-function" else 'if os.environ.get("APP_LOAD"):'
        head_chunks.append(block(header, [paused]))
    elif way == "on-chain":
        head_chunks.append(block("try:", [paused]) + block("except ImportError:", ["pass"]))
    elif way in ("translated", "handler-test"):
        raised = "RuntimeError" if way == "translated" else "StopIteration"
        head_chunks.append(block("try:", [paused]) + block(f"except {raised}:", ["pass"]))
    else:
        head_chunks.append([paused])
    if way == "package-renamed":
        # The relative import then finds the module of the other package.
        apart = "/".join(filter(None, [src, "apart"]))
        files[f"{apart}/__init__.py"] = ""
        files[f"{apart}/{names[1]}.py"] = _module([f"helper_{names[1]} = len"])
        head_chunks.insert(0, ['__package__ = "apart"'])
    elif way == "defined-first":
        head_chunks.insert(0, helper)
    elif way == "branch-bound":
        imports.append("import os")
        head_chunks.insert(0, block('if not os.environ.get("APP_SKIP_BIND"):', [f"helper_{head} = len"]))
    elif way == "star":
        files[f"{base}/common.py"] = _module(helper)
        head_chunks.insert(0, [f"from {pkg}.common import *"])
    elif way == "getattr":
        head_chunks.insert(0, block("def __getattr__(name):", ["return len"]))
    elif way == "globals":
        head_chunks.insert(0, [f'globals()["helper_{head}"] = len'])
    elif way == "global-function":
        head_chunks.insert(0, block("def setup():", [f"global helper_{head}", f"helper_{head} = len"]) + ["", "", "setup()"])
    head_text = _module(imports, *head_chunks, helper)
    if in_package:
        below = {"submodule": ".py", "directory": "/table.py", "data-directory": "/table.json"}[way]
        files[f"{base}/{head}/__init__.py"] = head_text
        files[f"{base}/{head}/helper_{head}{below}"] = "[]\n" if way == "data-directory" else "VALUE = 0\n"
    else:
        files[f"{base}/{head}.py"] = head_text
    for i, name in enumerate(names[1:-1], 1):
        own = [f"def helper_{name}():", f"    return {i}"]
        files[f"{base}/{name}.py"] = _module(own, [_hop(rng, pkg, names[i + 1], relative[name])])
    own = [f"def helper_{last}():", f"    return {size - 1}"]
    statement = failing
    uses = block(f"def uses_{head}():", [f"return helper_{head}()"])
    before, imports = [], []
    if way == "dunder":
        statement = f"from {pkg}.{head} import __name__ as {head}_name"
        uses = block(f"def uses_{head}():", [f"return {head}_name"])
    if way == "failing-in-function":
        failing_chunk = []
        uses = block(f"def uses_{head}():", [statement, "", f"return helper_{head}()"])
    elif way in ("at-statement", "exception"):
        caught = "ImportError" if way == "at-statement" else "Exception"
        failing_chunk = block("try:", [statement]) + block(f"except {caught}:", [f"helper_{head} = None"])
    elif way == "suppress":
        imports.append("import contextlib")
        failing_chunk = block("with contextlib.suppress(ImportError):", [statement])
    elif way == "translated":
        failing_chunk = block("try:", [statement]) + block("except ImportError as error:", ["raise RuntimeError from error"])
    elif way == "handler-test":
        # Python evaluates the test, which raises, before the clause's body.
        failing_chunk = block("try:", [statement]) + block("except next(iter(())):", ["raise"])
    else:
        failing_chunk = [statement]
    if way in ("attribute", "setattr"):
        store = f"_{head}.helper_{head} = len" if way == "attribute" else f'setattr(_{head}, "helper_{head}", len)'
        before = [f"import {pkg}.{head} as _{head}", "", store]
    last_text = _module(imports, own, before, failing_chunk, uses)
    files[f"{base}/{last}.py"] = last_text
    init_chunks = []
    if way == "package-branch":
        init_chunks = [["import os"], block('if not os.environ.get("APP_LAZY"):', [f"from {pkg} import {names[1]}"])]
    elif way in ("unseen", "unseen-handled", "unseen-bound"):
        load = [f"from {pkg} import _speedups"]
        if way == "unseen-handled":
            load = block("try:", load) + block("except ImportError:", ["_speedups = None"])
        elif way == "unseen-bound":
            load = [f"from {pkg} import _speedups as impl", "_speedups = impl"]
        init_chunks = [load]
        # Built to a module without source before the run (`import_runs.py`), as a compiled
        # extension is.
        files[f"{base}/_speedups.pyx"] = _module([f"import {pkg}.{names[1]}"], ["FAST = 1"])
    elif way == "loader-function":
        files[f"{base}/loader.py"] = _module(block("def warm():", [f"import {pkg}.{names[1]}"]))
        init_chunks = [[f"from {pkg}.loader import warm"], ["warm()"]]
    elif way == "decorator":
        files[f"{base}/loader.py"] = _module(block("def warm(f):", [f"import {pkg}.{names[1]}", "", "return f"]))
        init_chunks = [[f"from {pkg}.loader import warm"], ["@warm", *block("def use():", ["return None"])]]
    elif way == "function-fromlist":
        files[f"{base}/loader.py"] = _module(block("def warm():", [f'__import__("{pkg}", fromlist=["{names[1]}"])']))
        init_chunks = [[f"from {pkg}.loader import warm"], ["warm()"]]
    elif way == "fromlist":
        init_chunks = [[f'__import__("{pkg}", fromlist=["{names[1]}"])']]
    elif way == "by-name":
        inner = f'import_module("{pkg}.{names[1]}").__name__'
        init_chunks = [["from importlib import import_module"], [f'import_module("{pkg}.{head}", {inner})']]
    elif way == "star-all":
        files[f"{base}/plugins/__init__.py"] = '__all__ = ["first"]\n'
        files[f"{base}/plugins/first.py"] = _module([f"import {pkg}.{names[1]}"])
        init_chunks = [[f"from {pkg}.plugins import *"]]
    elif way == "star-while-paused":
        files[f"{base}/bridge.py"] = _module([f"from {pkg} import *"])
        init_chunks = [[f'__all__ = ["{names[1]}"]'], [f"import {pkg}.bridge"], ["__all__ = []"]]
    elif way == "lazy":
        # The read of the name from another module loads it.
        files[f"{base}/lazy.py"] = _module([f"lazy import {pkg}.{names[1]} as late"])
        init_chunks = [[f"from {pkg}.lazy import late"]]
    elif way in ("hook", "hook-for-checkers"):
        serve = block('if name == "thing":', [f"import {pkg}.{names[1]}", "", "return 1"])
        hook = block("def __getattr__(name):", [*serve, "raise AttributeError(name)"])
        typed = [["from typing import TYPE_CHECKING"], block("if TYPE_CHECKING:", ["thing = 1"])]
        files[f"{base}/lazy.py"] = _module(*(typed if way == "hook-for-checkers" else []), hook)
        init_chunks = [[f"from {pkg}.lazy import thing"]]
    elif way == "path-probe":
        # Python asks a module for `__path__` before it takes a name from it.
        hook = block("def __getattr__(name):", [f"import {pkg}.{names[1]}", "", "raise AttributeError(name)"])
        files[f"{base}/lazy.py"] = _module(["thing = 1"], hook)
        init_chunks = [[f"from {pkg}.lazy import thing"]]
    elif way == "alias-of-hooked":
        # The package has no attribute `side` while `side` loads: the alias asks its hook.
        serve = block('if name == "side":', [f"import {pkg}.{names[1]}"])
        files[f"{base}/side.py"] = _module([f"import {pkg}.back"])
        files[f"{base}/back.py"] = _module([f"import {pkg}.side as side"])
        init_chunks = [block("def __getattr__(name):", [*serve, "raise AttributeError(name)"]), [f"import {pkg}.side"]]
    elif way == "package-hook":
        serve = block(f'if name == "{names[1]}":', ["return dict()"])
        init_chunks = [block("def __getattr__(name):", [*serve, "raise AttributeError(name)"])]
    elif way == "package-globals":
        init_chunks = [[f'globals()["{names[1]}"] = len']]
    elif way == "package-first":
        # The name is bound when the first module takes it, so the submodule does not load.
        init_chunks = [[f"{names[1]} = len", f"import {pkg}.{head}", f"from {pkg} import {names[1]}"]]
    elif way == "package-first-checked":
        checked = block("if TYPE_CHECKING:", [f"import {pkg}.{names[1]}"])
        bound = [f"{names[1]} = len", f"import {pkg}.{head}", f"from {pkg} import {names[1]}"]
        init_chunks = [["from typing import TYPE_CHECKING"], checked, bound]
    elif way == "package-name":
        # Python looks for the submodule below the name the package gives itself.
        apart = "/".join(filter(None, [src, "apart"]))
        files[f"{apart}/__init__.py"] = ""
        files[f"{apart}/{names[1]}.py"] = _module([f"helper_{names[1]} = len"])
        init_chunks = [['__name__ = "apart"']]
    elif way == "mangled":
        # In the class, Python reads the module as `_Settings__fast`.
        files[f"{base}/__fast.py"] = "FAST = 1\n"
        files[f"{base}/_Settings__fast.py"] = _module([f"import {pkg}.{names[1]}"], ["FAST = 1"])
        init_chunks = [block("class Settings:", ["from .__fast import FAST"])]
    elif way == "renamed-flag":
        # The second pass of the loop reads the name bound again.
        guarded = block("if checking:", [f"import {pkg}.{names[1]}"])
        init_chunks = [["from typing import TYPE_CHECKING as checking"], block("for _ in range(2):", [*guarded, "checking = True"])]
    elif way == "unseen-namespace":
        # A directory without `__init__.py`, with a module built without source.
        apart = "/".join(filter(None, [src, "apart"]))
        files[f"{apart}/seen.py"] = "FAST = 1\n"
        files[f"{apart}/_speedups.pyx"] = _module([f"import {pkg}.{names[1]}"], ["FAST = 1"])
        init_chunks = [["from apart import _speedups"]]
    elif way == "second-root":
        # Python finds the file beside `src` first, and heki takes the one below it.
        files["shared.py"] = _module([f"import {pkg}.{names[1]}"])
        files["src/shared.py"] = ""
        init_chunks = [["import shared"]]
    elif way == "package-store":
        files[f"{base}/names.py"] = _module([f"import {pkg} as package"], [f"package.{names[1]} = len"])
        init_chunks = [[f"import {pkg}.names"]]
    elif way in ("sys-modules", "sys-modules-update"):
        stand_in = f'_stand_in = types.ModuleType("{pkg}.{names[1]}")'
        store = (
            f'sys.modules["{pkg}.{names[1]}"] = _stand_in'
            if way == "sys-modules"
            else f'sys.modules.update({{"{pkg}.{names[1]}": _stand_in}})'
        )
        init_chunks = [["import sys", "import types"], [stand_in, f"_stand_in.helper_{names[1]} = len", store]]
    if init_chunks:
        files[init] = _module(*init_chunks)
    if way == "short-name":
        # A script in the package importing a module of the ring by its short name, which
        # works when it runs from its own directory, and gives the file a second name.
        files[f"{base}/run.py"] = _module([f"import {names[1]}"])
    elif way == "second-directory":
        # A tool naming the package from the directory holding it.
        files["tools/report.py"] = _module([f"from app.{head} import helper_{head}"])
    fails = strip in (None, "Installed names", "Spelled names")
    fails_at = [f"{base}/{last}.py", _line_of(last_text, statement)] if fails else None
    roots = ["", src] if way == "second-root" else [src]
    return ImportProgram(files, f"{pkg}.{head}", roots=roots, fails_at=fails_at)


# The ways `imp104` strips each premise of its claim: the installed package imports the module,
# or the import never runs on load, or the project builds no distribution. "No dynamic loading"
# is stripped for a table that lists it.
IMP104_WAYS = {
    "Package code": ["no-metadata-src", "no-metadata-python"],
    "Development code": ["find-ships", "listed", "setup-script", "hatch-force-include"],
    "Module": ["by-name"],
    "Runs on load": ["function", "branch", "main-guard"],
    "No handler": ["module-not-found", "import-error", "suppress"],
    "No dynamic loading": ["sys-modules"],
}

# The build backends whose shipped files heki reads, with the layouts each builds here: the
# requirement, the backend, and the settings naming the package.
IMP104_BACKENDS = {
    "setuptools": ("setuptools>=61", "setuptools.build_meta"),
    "setuptools-list": ("setuptools>=61", "setuptools.build_meta"),
    "setuptools-find": ("setuptools>=61", "setuptools.build_meta"),
    "hatch": ("hatchling", "hatchling.build"),
    "uv": ("uv_build", "uv_build"),
    "flit": ("flit_core>=3.4,<4", "flit_core.buildapi"),
}


def _backend_settings(backend, src):
    """The settings of `backend` naming the package `app` in the layout (`src` or flat)."""
    if backend == "setuptools-list":
        return '\n[tool.setuptools]\npackages = ["app"]\n'
    if backend == "setuptools-find":
        return '\n[tool.setuptools.packages.find]\nwhere = ["src"]\n' if src else '\n[tool.setuptools.packages.find]\ninclude = ["app*"]\n'
    if backend == "hatch" and not src:
        return '\n[tool.hatch.build.targets.wheel]\npackages = ["app"]\n'
    if backend == "uv" and not src:
        return '\n[tool.uv.build-backend]\nmodule-root = ""\n'
    return ""


def imp104(rng, strip):
    """A project distributing the package `app` whose module `app.report` imports development
    code at its top: a test helper beside the package, or, in a src layout, a script outside the
    source root. Importing `app.report` from the wheel the project builds raises
    `ModuleNotFoundError` there."""
    way = rng.choice(IMP104_WAYS[strip]) if strip else None
    backend = rng.choice(list(IMP104_BACKENDS))
    if way in ("find-ships", "listed", "setup-script"):
        backend = "setuptools-find" if way == "find-ships" else "setuptools-list" if way == "listed" else "setuptools"
    elif way == "hatch-force-include":
        backend = "hatch"
    src = "" if backend == "setuptools-list" or way in ("find-ships", "listed", "setup-script") else rng.choice(["", "src"])
    if way == "no-metadata-src":
        src = "src"
    elif way == "no-metadata-python":
        src = "python"
    base = "/".join(filter(None, [src, "app"]))
    # A test helper, or a script outside the source root, which only a src layout or
    # `packages.find` leaves out of the package.
    outside = src == "src" or backend == "setuptools-find"
    dev = rng.choice(["tests.helpers", "scripts.tool"]) if outside and way != "find-ships" else "tests.helpers"
    dev_package, dev_name = dev.split(".")
    files = {
        f"{base}/__init__.py": "",
        f"{dev_package}/{dev_name}.py": _module(block("def make():", ["return 1"])),
    }
    if way in ("find-ships", "listed", "setup-script") or (dev_package == "tests" and rng.random() < 0.5):
        files[f"{dev_package}/__init__.py"] = ""
    if not way or not way.startswith("no-metadata"):
        settings = _backend_settings(backend, src)
        if way == "find-ships":
            settings = '\n[tool.setuptools.packages.find]\nwhere = ["."]\n'
        elif way == "listed":
            settings = '\n[tool.setuptools]\npackages = ["app", "tests"]\n'
        elif way == "hatch-force-include":
            settings = '\n[tool.hatch.build.targets.wheel.force-include]\n"tests" = "tests"\n'
            if not src:
                settings = '\n[tool.hatch.build.targets.wheel]\npackages = ["app"]\n' + settings
        files["pyproject.toml"] = _project_table("app", IMP104_BACKENDS[backend]) + settings
    if way == "setup-script":
        files["setup.py"] = _module(["from setuptools import find_packages, setup"], ["setup(packages=find_packages())"])
    statement = rng.choice(
        [f"from {dev} import make", f"import {dev}", f"from {dev_package} import {dev_name}"]
    )
    used = {f"from {dev} import make": "make()", f"import {dev}": f"{dev}.make()"}.get(statement, f"{dev_name}.make()")
    imports, body = [], [statement]
    if way == "by-name":
        imports = ["import importlib", "import os"]
        statement = 'helpers = importlib.import_module(os.environ.get("APP_HELPERS", "json"))'
        body, used = [statement], "helpers"
    elif way == "function":
        body = []
    elif way == "branch":
        imports = ["import os"]
        body = block('if os.environ.get("APP_DEV"):', [statement])
    elif way == "main-guard":
        body = []
    elif way in ("module-not-found", "import-error"):
        caught = "ModuleNotFoundError" if way == "module-not-found" else "ImportError"
        body = block("try:", [statement]) + block(f"except {caught}:", ["pass"])
    elif way == "suppress":
        imports = ["import contextlib"]
        body = block("with contextlib.suppress(ImportError):", [statement])
    sample = block("def sample():", ([statement, ""] if way == "function" else []) + [f"return {used}"])
    guard = block('if __name__ == "__main__":', [statement, "", f"print({used})"]) if way == "main-guard" else []
    report_text = _module(imports, body, sample, guard)
    files[f"{base}/report.py"] = report_text
    if way == "sys-modules":
        files[f"{base}/__init__.py"] = _module(
            ["import sys", "import types"],
            [
                f'_helpers = types.ModuleType("{dev}")',
                "_helpers.make = len",
                f'sys.modules.setdefault("{dev_package}", types.ModuleType("{dev_package}"))',
                f'sys.modules.setdefault("{dev}", _helpers)',
            ],
        )
    builds = not (way or "").startswith("no-metadata")
    # The wheel installs the module below the source root.
    fails_at = ["app/report.py", _line_of(report_text, statement)] if strip is None else None
    return ImportProgram(files, "app.report", fails_at=fails_at, source_root=src, builds=builds)


IMP201_WAYS = {
    "Judged importer": ["outside-importers", "excluded-importer"],
    "Module loaded": ["dynamic-name", "unpacked-level", "module-read", "name-of-the-package", "main-guard-step"],
    "Breaks the contract": ["allowed-target", "excluded-pair", "type-checking"],
}


def imp201(rng, strip):
    """A layered package `app` (`app.core` must not import `app.web`) where `app.core.models`
    imports `app.web.views`, or with one premise of `IMP201` stripped."""
    way = rng.choice(IMP201_WAYS[strip]) if strip else None
    files = {
        "app/__init__.py": "",
        "app/core/__init__.py": "",
        "app/web/__init__.py": "",
        "app/web/views.py": "VALUE = 1\n",
    }
    importers = '["app.core.*"]'
    forbid = '["app.web.*"]'
    extra = []
    if way == "outside-importers":
        importers = '["app.other.*"]'
    elif way == "excluded-importer":
        extra.append('exclude = ["app.core.models"]')
    elif way == "allowed-target":
        extra.append('allow-imports = ["app.web.views"]')
    elif way == "excluded-pair":
        extra.append('exclude = [{ importer = "app.core.models", imported = "app.web.views" }]')
    elif way == "module-read":
        extra.append('module-reads = "report"')
    elif way == "name-of-the-package":
        files["app/web/__init__.py"] = "class views: ...\n"
    elif way == "main-guard-step":
        extra.append('reach = "import-time"')
        files["app/tool.py"] = _module(block('if __name__ == "__main__":', ["import app.web.views"]))
    elif way == "unpacked-level":
        forbid = '["views"]'
        files["views.py"] = "VALUE = 2\n"
        files["app/core/views.py"] = "VALUE = 3\n"

    if way == "dynamic-name":
        models = _module(
            ["import importlib", "import os"],
            ['MOD = importlib.import_module(os.environ.get("APP_WEB", "json"))'],
        )
    elif way == "unpacked-level":
        models = _module(['MOD = __import__("views", globals(), **{"level": 1})'])
    elif way == "name-of-the-package":
        models = _module(["from app.web import views"])
    elif way == "main-guard-step":
        models = _module(["import app.tool"])
    elif way == "module-read":
        models = _module(
            ["from typing import TYPE_CHECKING", "import app as obj"],
            block("class Other:", ["web = 42"]),
            block("if not TYPE_CHECKING:", ["obj = Other()"]),
            block("def read():", ["return obj.web"]),
        )
    elif way == "type-checking":
        models = _module(
            ["from typing import TYPE_CHECKING"],
            block("if TYPE_CHECKING:", ["import app.web.views"]),
        )
    else:
        statement = rng.choice(["import app.web.views", "from app.web import views"])
        models = _module([statement])
    files["app/core/models.py"] = models
    contract = [
        "",
        "[[import-boundaries]]",
        'name = "core layer"',
        f"importers = {importers}",
        f"forbid-imports = {forbid}",
        *extra,
        "",
    ]
    files["heki.toml"] = "\n".join(contract)
    return ImportProgram(files, "app.core.models", roots=[""], fails_at=None)


# The ways `imp302` strips each premise of its claim. Importing the package completes: nothing it
# loads imports the module, a handler takes the failure, or an installed distribution provides it. The
# package of `left-out` fails where it imports the module that its build leaves out, and one whose
# load the project ends for want of the extra ("Not refused before") fails there.
IMP302_WAYS = {
    "Base module": ["unloaded", "plugin", "command"],
    "Load chain": ["function", "branch", "type-checking", "left-out"],
    "Unhandled failure": ["module-not-found", "import-error", "suppress"],
    "Not refused before": ["raised-again", "own-error", "exits", "system-exit", "of-the-extra", "checking-module", "on-a-branch", "in-a-function", "in-a-class-body", "of-no-extra", "after-a-look", "in-a-called-look", "of-no-metadata", "after-a-flag", "on-a-called-flag", "around-a-call"],
    "Distribution": ["mapped", "unknown"],
    "No copy": ["vendored"],
    "Known dependencies": ["dynamic"],
    "Not installed otherwise": [
        "dependency",
        "transitive",
        "dependency-extra",
        "own-extra",
        "marker",
        "second-version",
        "no-lock",
        "stale-lock",
        "other-build",
    ],
    "Unchanged imports": [
        "sys-modules",
        "sys-path",
        "meta-path",
        "path-hooks",
        "import-function",
        "add-site-directory",
        "lazy-imports",
        "lazy-filter",
        "exec",
    ],
}

# Code of the package that gives the import a module, or makes it lazy.
IMP302_FINDER = [
    "class Stands:",
    "    def find_spec(self, name, path=None, target=None):",
    "        if name in NAMES:",
    "            spec = importlib.util.spec_from_loader(name, self, is_package=True)",
    "            spec.submodule_search_locations = sys.path",
    "            return spec",
    "",
    "    def create_module(self, spec):",
    "        return None",
    "",
    "    def exec_module(self, module):",
    "        module.load = len",
]


def _imp302_changes(way, names):
    """The lines that change what the import of the last of `names`, a module and the packages holding
    it, finds in the way `way`, or when it runs."""
    listed = f"NAMES = {names!r}"
    stands = [f'sys.modules.setdefault("{of}", types.ModuleType("{of}")).load = len' for of in names]
    beside = 'os.path.join(os.path.dirname(__file__), "_more")'
    return {
        "sys-modules": [["import sys", "import types"], stands],
        "sys-path": [["import os", "import sys"], [f"sys.path.insert(0, {beside})"]],
        "meta-path": [["import importlib.util", "import sys"], [listed], IMP302_FINDER, ["sys.meta_path.append(Stands())"]],
        # The path of the standard library's archive, which is no file.
        "path-hooks": [
            ["import importlib.util", "import sys"],
            [listed],
            IMP302_FINDER,
            block("def stand(path):", [*block('if not path.endswith(".zip"):', ["raise ImportError(path)"]), "return Stands()"]),
            ["sys.path_hooks.insert(0, stand)", "sys.path_importer_cache.clear()"],
        ],
        "import-function": [
            ["import builtins", "import types"],
            [listed, "imported = builtins.__import__"],
            block(
                "def stand(name, *args, **kwargs):",
                [*block("if name in NAMES:", ["return types.SimpleNamespace(load=len)"]), "return imported(name, *args, **kwargs)"],
            ),
            ["builtins.__import__ = stand"],
        ],
        "add-site-directory": [["import os", "import site"], [f"site.addsitedir({beside})"]],
        "lazy-imports": [["import sys"], ['sys.set_lazy_imports("all")']],
        "lazy-filter": [["import sys"], ["sys.set_lazy_imports_filter(lambda *names: True)", 'sys.set_lazy_imports("all")']],
        "exec": [[f"exec({chr(10).join(['import sys', 'import types', *stands])!r})"]],
    }[way]

# The distributions of the extra `more`, with the module each provides.
IMP302_EXTRAS = [("redis", "redis"), ("PyYAML", "yaml"), ("ruamel.yaml", "ruamel.yaml")]


def _uv_lock(required, read, packages):
    """The `uv.lock` of the project `app`: its dependencies as resolved (`required`) and as uv
    read them (`read`), and its other packages, each a name and the lines of its entry."""
    entries = [
        ["version = 1", "revision = 3", 'requires-python = ">=3.12"'],
        ["[[package]]", 'name = "app"', 'version = "0"', 'source = { editable = "." }', f"dependencies = [{required}]"],
        ["[package.metadata]", f"requires-dist = [{read}]"],
        *(["[[package]]", f'name = "{name}"', 'version = "1"', *lines] for name, lines in packages),
    ]
    return "\n\n".join("\n".join(entry) for entry in entries) + "\n"


def _stand_in(module):
    """The files of a distribution that provides `module`, installed beside the package."""
    return {module.replace(".", "/") + ".py": "load = connect = len\n"}


# How a handler of the package ends the load, by the way of "Not refused before".
IMP302_REFUSALS = {
    "raised-again": "raise",
    "own-error": 'raise ImportError("install app[more]") from error',
    "exits": 'sys.exit("install app[more]")',
    "system-exit": 'raise SystemExit("install app[more]")',
}


def _imp302_refusal(rng, way, module):
    """The code that ends the load where `module` is missing, and the statement it ends at."""
    ending = IMP302_REFUSALS.get(way) or rng.choice(sorted(IMP302_REFUSALS.values()))
    guarded = f"import {module}"
    caught = rng.choice(["ImportError", "ModuleNotFoundError"])
    body = block("class Needs:", [guarded]) if way == "in-a-class-body" else [guarded]
    if way in ("after-a-look", "after-a-flag", "on-a-called-flag"):
        ending = rng.choice(['raise ImportError("install app[more]")', IMP302_REFUSALS["exits"]])
    code = block("try:", body) + block(f"except {caught} as error:", [ending])
    if way == "after-a-look":
        # A look for a submodule would import the package holding it.
        top = module.split(".")[0]
        code = ["import importlib.util"] + block(f'if importlib.util.find_spec("{top}") is None:', [ending])
    elif way == "in-a-called-look":
        top = module.split(".")[0]
        asks = "import importlib.util", "def missing(name):", "    return importlib.util.find_spec(name) is None", ""
        ending = 'raise ImportError("install app[more]")'
        code = [*asks, *block("def needs_more():", block(f'if missing("{top}"):', [ending])), "", "needs_more()"]
    elif way == "of-no-metadata":
        # The program's interpreter has no metadata of the distribution, and `version` raises there.
        ending = "return metadata.version(name)"
        code = ["from importlib import metadata", *block("def needs_more(name):", [ending]), "", 'needs_more("app-more")']
    elif way == "after-a-flag":
        code = block("try:", [guarded, "more = True"]) + block(f"except {caught}:", ["more = False"]) + block("if not more:", [ending])
    elif way == "on-a-called-flag":
        stored = block("try:", [guarded, "more = True"]) + block(f"except {caught}:", ["more = False"])
        code = [*stored, "", *block("def needs_more():", block("if not more:", [ending])), "", "needs_more()"]
    elif way == "around-a-call":
        code = block("def needs_more():", body) + block("try:", ["needs_more()"]) + block(f"except {caught} as error:", [ending])
    if way == "on-a-branch":
        code = block('if "APP_MORE" not in os.environ:', code)
    called = ["needs_more()"] if way == "in-a-function" else []
    if called:
        code = block("def needs_more():", code)
    return _module(["import os", "import sys"], code, called), guarded if ending == "raise" else ending


def imp302(rng, strip):
    """A project distributing the package `app`, whose import loads, through none to two of its
    modules, one that imports a distribution of the extra `more`. It is installed without that
    extra, with stand-ins for the distributions its `uv.lock` resolves, or without any
    dependency: importing `app` raises `ModuleNotFoundError` there."""
    way = rng.choice(IMP302_WAYS[strip]) if strip else None
    # setuptools ships no directory below a package it is given by name.
    beside = way in ("vendored", "sys-path", "add-site-directory")
    backends = [b for b in IMP104_BACKENDS if not beside or not b.startswith("setuptools")]
    backend = "setuptools-list" if way in ("dynamic", "left-out") else rng.choice(backends)
    src = "" if backend == "setuptools-list" else rng.choice(["", "src"])
    base = "/".join(filter(None, [src, "app"]))
    distribution, module = rng.choice(IMP302_EXTRAS)
    name = distribution.lower().replace(".", "-")

    chain = ["__init__", *rng.sample(["core", "store"], rng.randrange(3))]
    if way in ("unloaded", "plugin", "command"):
        chain = ["cli" if way == "command" else "store"]
    elif way == "left-out":
        chain = ["__init__", "store"]
    statement = rng.choice([f"import {module}", f"from {module} import load"])
    if way == "unknown":
        statement = "import blobs"
    hops = [_hop(rng, "app", target, rng.choice([True, False])) for target in chain[1:]]
    broken = rng.randrange(len(chain)) if strip in ("Load chain", "Unhandled failure") and way != "left-out" else None
    # A subpackage that `packages` does not name.
    paths = {loaded: f"{base}/{loaded}/__init__.py" if way == "left-out" and loaded == "store" else f"{base}/{loaded}.py" for loaded in chain}
    files = {f"{base}/__init__.py": ""}
    for i, (loaded, line) in enumerate(zip(chain, [*hops, statement])):
        imports, body, in_helper = [], [line], []
        if i != broken:
            pass
        elif way == "function":
            body, in_helper = [], [line, ""]
        elif way == "branch":
            imports, body = ["import os"], block('if os.environ.get("APP_MORE"):', [line])
        elif way == "type-checking":
            imports, body = ["from typing import TYPE_CHECKING"], block("if TYPE_CHECKING:", [line])
        elif way == "suppress":
            imports, body = ["import contextlib"], block("with contextlib.suppress(ImportError):", [line])
        else:
            caught = "ModuleNotFoundError" if way == "module-not-found" else "ImportError"
            body = block("try:", [line]) + block(f"except {caught}:", ["pass"])
        helper = block(f"def helper_{loaded.strip('_')}():", [*in_helper, "return 1"])
        files[paths[loaded]] = _module(imports, body, helper)
    if way == "vendored":
        files[f"{base}/_vendor/{module.replace('.', '/')}.py"] = "load = len\n"
        path = "sys.path.insert(0, os.path.join(os.path.dirname(__file__), \"_vendor\"))"
        files[f"{base}/__init__.py"] = _module(["import os", "import sys"], [path]) + files[f"{base}/__init__.py"]

    refused_at = None
    if strip == "Not refused before":
        refusal, end = _imp302_refusal(rng, way, "msgpack" if way in ("of-the-extra", "of-no-extra") else module)
        loaded = rng.choice(chain)
        path = paths[loaded]
        if way == "checking-module":
            files[path] = _module([_hop(rng, "app", "checks", rng.choice([True, False]))]) + files[path]
            loaded, path = "checks", f"{base}/checks.py"
        files[path] = refusal + files.get(path, _module(block("def helper_checks():", ["return 1"])))
        refused_at = [f"app/{loaded}.py", _line_of(files[path], end)]

    if strip == "Unchanged imports":
        names = sorted({module.split(".")[0], module})
        files[f"{base}/__init__.py"] = _module(*_imp302_changes(way, names)) + files[f"{base}/__init__.py"]
        if beside:
            # A package of its own, so no copy a `sys.path` entry would name by itself.
            files[f"{base}/_more/__init__.py"] = ""
            files[f"{base}/_more/{module.replace('.', '/')}.py"] = "load = len\n"

    # What the project depends on, and what each way installs with it.
    depends = way in IMP302_WAYS["Not installed otherwise"] or way in ("mapped", "unknown") or rng.random() < 0.6
    asked = {"dependency-extra": '"httpx[cache]"', "own-extra": '"httpx", "app[more]"', "dependency": f'"httpx", "{distribution}"'}
    required = asked.get(way, '"httpx"') if depends else ""
    edge = f'{{ name = "{name}" }}'
    httpx = ['dependencies = [{ name = "anyio" }]']
    if way in ("transitive", "no-lock", "stale-lock"):
        httpx = [f'dependencies = [{{ name = "anyio" }}, {edge}]']
    elif way == "marker":
        httpx = [f'dependencies = [{{ name = "{name}", marker = "python_full_version >= \'3.12\'" }}]']
    elif way == "dependency-extra":
        httpx += ["", "[package.optional-dependencies]", f"cache = [{edge}]"]
    elif way == "other-build":
        httpx = [f'dependencies = [{{ name = "{name}-binary" }}]']
    packages = [("httpx", httpx), ("anyio", ['dependencies = [{ name = "httpx" }]']), (name, []), (f"{name}-binary", [])]
    more = [distribution, "msgpack"] if way == "of-the-extra" else [distribution]
    packages += [(other, []) for other in more[1:]]
    if way == "second-version":
        packages.append(("httpx", [f"dependencies = [{edge}]"]))
    resolved = {
        "dependency": f'{{ name = "httpx" }}, {edge}',
        "own-extra": f'{{ name = "httpx" }}, {edge}',
        "dependency-extra": '{ name = "httpx", extra = ["cache"] }',
    }.get(way, '{ name = "httpx" }')
    read = {
        "dependency": resolved,
        "own-extra": '{ name = "httpx" }, { name = "app", extras = ["more"] }',
        "stale-lock": '{ name = "anyio" }',
    }.get(way, '{ name = "httpx" }')
    read += "".join(f', {{ name = "{other}", marker = "extra == \'more\'" }}' for other in [name, *more[1:]])
    if depends and way not in ("no-lock", "dynamic"):
        files["uv.lock"] = _uv_lock(resolved, read, packages)
    installs = {**_stand_in("httpx"), **_stand_in("anyio")} if depends else {}
    if strip == "Not installed otherwise" or way in ("dynamic", "mapped"):
        installs.update(_stand_in(module))
    elif way == "unknown":
        installs.update(_stand_in("blobs"))

    listed = "" if way == "dynamic" else f"dependencies = [{required}]\n"
    extra = f'\n[project.optional-dependencies]\nmore = {json.dumps(more)}\n'
    settings = _backend_settings(backend, src)
    if way == "dynamic":
        listed = 'dynamic = ["dependencies"]\n'
        settings += '\n[tool.setuptools.dynamic]\ndependencies = { file = ["requirements.txt"] }\n'
        files["requirements.txt"] = f"{distribution}\n"
    if way == "command" or (way != "plugin" and rng.random() < 0.3):
        extra += '\n[project.scripts]\napp = "app.cli:helper_cli"\n'
        files.setdefault(f"{base}/cli.py", _module(block("def helper_cli():", ["return 1"])))
    elif way == "plugin":
        extra += '\n[project.entry-points."other.plugins"]\napp = "app.store"\n'
    if way == "mapped":
        files["heki.toml"] = f'\n[imports]\nmodule-distributions = {{ "{module}" = ["httpx"] }}\n'
    table = _project_table("app", IMP104_BACKENDS[backend])
    files["pyproject.toml"] = table + 'requires-python = ">=3.12"\n' + listed + extra + settings
    last = files[paths[chain[-1]]]
    fails_at = refused_at
    if strip is None:
        fails_at = [f"app/{chain[-1]}.py", _line_of(last, statement)]
    elif way == "left-out":
        fails_at = ["app/__init__.py", _line_of(files[paths["__init__"]], hops[0])]
    return ImportProgram(files, "app", fails_at=fails_at, source_root=src, builds=True, installs=installs)


IMPORT_BUILDERS = {"IMP102": imp102, "IMP104": imp104, "IMP201": imp201, "IMP302": imp302}

# The rules whose programs the oracle makes only when `--table-rules` names them: they run
# each program in fresh interpreters, and `IMP104` and `IMP302` build a wheel with the project's
# backend.
ON_REQUEST = frozenset(IMPORT_BUILDERS)


BUILDERS = {
    "EFF101": eff101,
    "EFF105": eff105,
    "EFF102": eff102,
    "EFF103": eff103,
    "EFF109": eff109,
    "EFF116": eff116,
    "DATA101": data101,
    "MUT101": mut101,
    "MUT106": mut106,
    "MUT110": mut110,
    "MUT111": mut111,
    "MUT114": mut114,
    "MUT115": mut115,
    "MUT118": mut118,
    "MUT119": mut119,
    **{rule: _opt_builder(rule) for rule in OPT_PATTERNS},
    "OPT113": opt113,
}

# The premises each builder strips. A table premise of a rule here that the builder does not
# strip is an error of `generate`: the generator has to grow with the table.
#
# Stripping makes the premise false by construction on an input the program runs, so an exact
# report of the rule is a false claim, except for the premises in `RELEVANCE`: those decide
# whether the rule reports at all (a cache without a key still shares its one result; a join
# over a call's result is still a join), so an exact report with one stripped is a departure
# from the rule page, counted apart.
STRIPS = {
    "EFF101": ["On the event loop", "Every return", "Every implementation", "Waits"],
    "EFF105": ["On the event loop", "Every return", "Every implementation", "Touches the file system"],
    "EFF102": ["Origin", "Every iteration", "Every return", "Every implementation", "Allocates"],
    "EFF103": ["Every iteration", "Every return", "Every implementation", "Sends"],
    "EFF109": ["Non-reentrant", "Held", "Same lock", "Every implementation", "Every return"],
    "EFF116": ["Generator function", "Every implementation", "Never iterated"],
    "DATA101": ["Loop-carried on every path", "Every iteration", "Origin", "Reallocates"],
    "MUT101": [
        "Cached property",
        "Reads on every path",
        "Every implementation",
        "Plain write",
        "Kept to the return",
    ],
    "MUT106": [
        "Single-pass",
        "Full first pass",
        "On every path",
        "Every iteration",
        "Nothing else taken",
        "Every implementation",
    ],
    "MUT110": ["Read-only parameter", "Passed as itself", "Changed at the line"],
    "MUT111": [
        "Cached property",
        "Reads on every path",
        "Every implementation",
        "Plain write",
        "Kept to the return",
        "Reads the property",
        "Runs the writer",
    ],
    "MUT114": ["Cached", "Keyed", "Container kind", "Same object", "Every implementation", "Changed in place"],
    "MUT115": ["Shallow copy", "Borrowed original", "Still shared", "Changed below the copy"],
    "MUT118": ["Object sentinel", "Held by the class", "Tested by identity", "Deep-copied"],
    "MUT119": ["New object", "Unnamed", "Changed in place"],
    **{
        rule: ["Builtin type by construction", "Loop-carried", "In a loop", "Rewrite proven safe"]
        for rule in ("OPT101", "OPT102", "OPT103")
    },
    **{
        rule: ["Builtin type by construction", "In a loop", "Rewrite proven safe"]
        for rule in ("OPT110", "OPT111", "OPT120", "OPT121", "OPT130")
    },
    "OPT113": [
        "Equality of keys",
        "Steps through inputs",
        "Idle on a mismatch",
        "Same collection, same keys",
    ],
    "IMP102": list(IMP102_WAYS),
    "IMP104": list(IMP104_WAYS),
    "IMP201": list(IMP201_WAYS),
    "IMP302": list(IMP302_WAYS),
}


RELEVANCE = {("MUT114", "Keyed"), ("OPT113", "Steps through inputs")}

# The rules whose reports all stay heuristic until their certification. The reports with no open
# premise are the claims.
CAPPED_RULES = frozenset({"MUT106"})

# The rules whose heuristic reports record the premises they leave open
# (`heki dump-open-premises`). With a premise stripped, such a report has to name it among them.
OPEN_PREMISE_RULES = frozenset(
    {"EFF101", "EFF105", "EFF102", "EFF103", "DATA101", "MUT106", "MUT110", "MUT114", *OPT_PATTERNS, "OPT113", *IMPORT_BUILDERS}
)


class TableError(Exception):
    pass


def check_table(table):
    """The rules of `table` (rule code to premise names) the builders cover, with every premise
    stripped; raises when the table has a premise a builder does not strip."""
    missing = []
    for code, builder_premises in STRIPS.items():
        names = table.get(code)
        if names is None:
            continue
        unknown = [p for p in names if p not in builder_premises]
        if unknown:
            missing.append(f"{code}: {unknown}")
    if missing:
        raise TableError("the premise table has premises the generator cannot strip: " + "; ".join(missing))
    covered = [code for code in STRIPS if code in table]
    if not covered:
        raise TableError("the heki prints no premise table (`heki rule --output-format json`)")
    return covered


def generate(seed, table):
    """A project for one rule of `table`: every premise established, or one stripped."""
    rules = check_table(table)
    rng = random.Random(seed)
    code = rng.choice(rules)
    premises = table[code]
    strip = rng.choice([None, *premises])
    if code in IMPORT_BUILDERS:
        program = IMPORT_BUILDERS[code](rng, strip)
        files = dict(program.files)
        extra_toml = files.pop("heki.toml", "")
        files["heki.toml"] = HEKI_TOML.format(rules=f'"{code}"') + extra_toml
        project = Project(seed, files, [], [f"table:{code}"])
        project.premise = {"rule": code, "stripped": strip, "premises": premises}
        project.imports = program.run()
        return project
    sc = _base_scenario(rng)
    BUILDERS[code](sc, strip)
    # After the builder: it may have asked for the container subclasses.
    sc.imports(_common_import(sc))
    files = {
        "app/__init__.py": "",
        "app/c0.py": sc.common_source(),
        "app/s0.py": _module_text(sc.main_imports, sc.main_defs),
        "data_s0.txt": "1\n2\nskip\n",
    }
    if sc.helper_defs:
        files["app/h0.py"] = _module_text(sc.helper_imports, sc.helper_defs)
    files["heki.toml"] = HEKI_TOML.format(rules=f'"{code}"')
    project = Project(seed, files, sc.entries, [f"table:{code}"])
    project.premise = {"rule": code, "stripped": strip, "premises": premises}
    return project
