#!/usr/bin/env python3
"""Run-time oracle of `IMP105` and `IMP106` (lazy module listings), one program per premise.

`IMP105` claims that a list joining a module's namespace with the table of the names its
`__getattr__` serves holds a name twice once the name was read. `IMP106` claims that `dir()` of
a module leaves out a name its literal `__all__` lists when only the hook serves it. Each base
module below makes the claim true on CPython, and each counterexample, with one premise false,
makes it false. `crates/heki/tests/e2e_lazy_listing.rs` asserts that heki reports the base
shapes and none of the counterexamples.

Usage: python3.15 tests/difftest/lazy_listing_counterexamples.py   (exit status 0 = all hold)
"""

from __future__ import annotations

import importlib
import sys
import tempfile
from pathlib import Path

HOOK = """
from importlib import import_module

_LAZY = {"Engine": "lazypkg._impl"}
__all__ = ["Engine"]


def __getattr__(name):
    if name not in _LAZY:
        raise AttributeError(name)
    value = getattr(import_module(_LAZY[name]), name)
    %s
    return value
"""
CACHE = "globals()[name] = value"
NO_CACHE = "pass"

MODULES = {
    # IMP105 base shapes: the hook binds what it serves and the listing keeps duplicates.
    "twice_display": HOOK % CACHE + "\n\ndef __dir__():\n    return sorted([*globals(), *_LAZY])\n",
    "twice_concat": HOOK % CACHE + "\n\ndef __dir__():\n    return list(globals()) + __all__\n",
    "twice_tuple": HOOK % CACHE + "\n\ndef __dir__():\n    return sorted((*globals(), *__all__))\n",
    "twice_filtered": HOOK % CACHE
    + "\n\ndef __dir__():\n    return [n for n in [*globals(), *_LAZY] if not n.startswith('_')]\n",
    # L2 false: the hook binds nothing.
    "once_unbound": HOOK % NO_CACHE + "\n\ndef __dir__():\n    return sorted([*globals(), *_LAZY])\n",
    # L3 false: a set, or `dict.fromkeys`, keeps each name once.
    "once_set": HOOK % CACHE + "\n\ndef __dir__():\n    return sorted({*globals(), *_LAZY})\n",
    "once_fromkeys": HOOK % CACHE
    + "\n\ndef __dir__():\n    return list(dict.fromkeys([*globals(), *_LAZY]))\n",
    # IMP106 base shape: no `__dir__`, the hook alone serves a name `__all__` lists.
    "missing": HOOK % NO_CACHE,
    # L4 false: a `__dir__` lists the table, or a statement binds the name.
    "listed": HOOK % NO_CACHE + "\n\ndef __dir__():\n    return sorted({*globals(), *_LAZY})\n",
    "bound": HOOK % NO_CACHE + "\n\nfrom lazypkg._impl import Engine\n",
}
SUBPACKAGE = """
import importlib

__all__ = ["tools"]


def __getattr__(name):
    if name == "tools":
        return importlib.import_module(".tools", __name__)
    raise AttributeError(name)


def __dir__():
    return list(globals()) + __all__
"""


def main() -> int:
    failures = []
    with tempfile.TemporaryDirectory() as root:
        pkg = Path(root, "lazypkg")
        pkg.mkdir()
        (pkg / "__init__.py").write_text("")
        (pkg / "_impl.py").write_text("class Engine:\n    pass\n")
        for name, text in MODULES.items():
            (pkg / f"{name}.py").write_text(text)
        (pkg / "sub").mkdir()
        (pkg / "sub" / "__init__.py").write_text(SUBPACKAGE)
        (pkg / "sub" / "tools.py").write_text("")
        sys.path.insert(0, root)

        def count_after_read(module: str, attr: str) -> int:
            m = importlib.import_module(f"lazypkg.{module}")
            getattr(m, attr)
            return dir(m).count(attr)

        for name in ("twice_display", "twice_concat", "twice_tuple", "twice_filtered"):
            if count_after_read(name, "Engine") != 2:
                failures.append(f"{name}: the listing should hold Engine twice")
        for name in ("once_unbound", "once_set", "once_fromkeys"):
            if count_after_read(name, "Engine") != 1:
                failures.append(f"{name}: the listing should hold Engine once")
        sub = importlib.import_module("lazypkg.sub")
        importlib.import_module("lazypkg.sub.tools")
        if dir(sub).count("tools") != 2:
            failures.append("sub: importing the submodule should list tools twice")
        if "Engine" in dir(importlib.import_module("lazypkg.missing")):
            failures.append("missing: dir() should leave Engine out")
        for name in ("listed", "bound"):
            if "Engine" not in dir(importlib.import_module(f"lazypkg.{name}")):
                failures.append(f"{name}: dir() should list Engine")
    for failure in failures:
        print(failure)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
