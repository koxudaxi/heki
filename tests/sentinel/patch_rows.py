"""The check of a `[[patches]]` row, shared by the Layer 2 sentinels (`verify_stdlib_kb.py`, and
the child interpreter of `verify_ecosystem_kb.py`, which receives this source): every position
the row names is a positional parameter of the callable, named as the patching APIs name that
role, its `parameters` are the callable's positional parameters in order and name every
position, and its options are parameters. A row naming its `container` takes
none as an argument, and the container is a mutable mapping."""

import importlib
import inspect
from collections.abc import MutableMapping

POSITIONAL = (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)

# The parameter names of each role. The value of the dotted spelling has none: it goes where the
# other spelling takes the name (`MonkeyPatch.setattr("pkg.api.run", f)`).
ROLE_NAMES = {
    "object": {"target", "obj", "dic", "in_dict"},
    "name": {"name", "attribute"},
    "value": {"value", "new", "values"},
    "dotted.target": {"target", "in_dict"},
    "dotted.value": None,
}


def patch_row_failures(symbol, row, owner, name):
    """The failures of the row `row` of `symbol`, the callable `name` of `owner`. A method read
    on its class takes its receiver first, which no position of the row counts."""
    parameters = list(inspect.signature(getattr(owner, name)).parameters.values())
    if inspect.isclass(owner) and inspect.isfunction(inspect.getattr_static(owner, name)):
        parameters = parameters[1:]
    positional = [p.name for p in parameters if p.kind in POSITIONAL]
    dotted = row.get("dotted", {})
    positions = {
        "object": row.get("object"),
        "name": row.get("name"),
        "value": row.get("value"),
        "dotted.target": dotted.get("target"),
        "dotted.value": dotted.get("value"),
    }
    failures = []
    for field, at in positions.items():
        if at is None:
            continue
        if at >= len(positional):
            failures.append(
                f"{symbol}: `{field} = {at}`, but it takes {len(positional)} positional parameter(s)"
            )
        elif ROLE_NAMES[field] is not None and positional[at] not in ROLE_NAMES[field]:
            failures.append(f"{symbol}: `{field} = {at}` is the parameter `{positional[at]}`")
    named_positions = row.get("parameters", [])
    if named_positions != positional[: len(named_positions)]:
        failures.append(
            f"{symbol}: `parameters = {named_positions!r}`, but its positional parameters are "
            f"{positional!r}"
        )
    failures += [
        f"{symbol}: `{field} = {at}` has no name in `parameters`"
        for field, at in positions.items()
        if at is not None and at >= len(named_positions)
    ]
    named = {p.name for p in parameters if p.kind != inspect.Parameter.VAR_KEYWORD}
    failures += [
        f"{symbol}: the option `{option}` is no parameter of it"
        for option in row.get("options", [])
        if option not in named
    ]
    failures += container_failures(symbol, row)
    return failures


def container_failures(symbol, row):
    """The failures of the `container` of an item row: it holds the items the call changes in
    place of an argument, so the row names no `object`, and it is a mutable mapping."""
    container = row.get("container")
    if container is None:
        return []
    if row.get("writes") != "item" or row.get("object") is not None:
        return [f"{symbol}: `container` needs `writes = \"item\"` and no `object`"]
    module, _, name = container.rpartition(".")
    value = getattr(importlib.import_module(module), name)
    if not isinstance(value, MutableMapping):
        return [f"{symbol}: `container = {container!r}` is no mutable mapping"]
    return []
