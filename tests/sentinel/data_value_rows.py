# The check of the `data_value` rows, shared by the sentinels of the standard library and of the
# distributions (prepended to their checks as source text).
#
# `data_value = "json"`: the loader builds a JSON value from a document of its format. The
# document holds `true`, `false`, `1`, `0`, `1.0`, a string, a list and a table: each comes back
# as exactly a `bool`, an `int`, a `float`, a `str`, a `list` or a `dict` with `str` keys (a
# `None` for null where the format has one), so `true` and `1` stay apart in what the loader
# builds while Python merges them under hashing and equality. A loader of a file is handed the
# document as a file object (text for `json.load`, bytes for `tomllib.load`).

import io as _io

_JSON_DOCUMENT = '{"t": true, "f": false, "one": 1, "zero": 0, "x": 1.0, "s": "a", "l": [true, 1], "d": {"k": null}}'
_YAML_DOCUMENT = "t: true\nf: false\none: 1\nzero: 0\nx: 1.0\ns: a\nl: [true, 1]\nd: {k: null}\n"
_TOML_DOCUMENT = 't = true\nf = false\none = 1\nzero = 0\nx = 1.0\ns = "a"\nl = [true, 1]\n[d]\nk = "v"\n'


def _data_document(symbol):
    # The document of the row's format, and the value the loader must build from it.
    expected = {
        "t": True,
        "f": False,
        "one": 1,
        "zero": 0,
        "x": 1.0,
        "s": "a",
        "l": [True, 1],
        "d": {"k": None},
    }
    if symbol in ("json.loads", "orjson.loads"):
        text = _JSON_DOCUMENT.encode() if symbol == "orjson.loads" else _JSON_DOCUMENT
        return (text,), {}, expected
    if symbol == "json.load":
        return (_io.StringIO(_JSON_DOCUMENT),), {}, expected
    if symbol.startswith("yaml."):
        if symbol == "yaml.load":
            import yaml

            return (_YAML_DOCUMENT,), {"Loader": yaml.SafeLoader}, expected
        return (_YAML_DOCUMENT,), {}, expected
    if symbol.startswith("tomllib."):
        expected["d"] = {"k": "v"}
        if symbol == "tomllib.load":
            return (_io.BytesIO(_TOML_DOCUMENT.encode()),), {}, expected
        return (_TOML_DOCUMENT,), {}, expected
    raise LookupError(f"{symbol}: the sentinel has no document of the row's format")


def _same_kinds(got, expected):
    # Equal and of exactly the same classes all the way down: `True == 1` alone would pass.
    if type(got) is not type(expected):
        return False
    if isinstance(expected, dict):
        return got.keys() == expected.keys() and all(
            type(k) is str and _same_kinds(got[k], v) for k, v in expected.items()
        )
    if isinstance(expected, list):
        return len(got) == len(expected) and all(map(_same_kinds, got, expected))
    return got == expected


def data_value_failures(symbol, loader, kind):
    if kind != "json":
        return [f"{symbol}: data_value {kind!r} is no kind the sentinel knows"]
    try:
        args, kwargs, expected = _data_document(symbol)
        got = loader(*args, **kwargs)
    except Exception as e:
        return [f"{symbol}: {e!r}"]
    if not _same_kinds(got, expected):
        return [f"{symbol}: builds {got!r}, not the JSON value {expected!r}"]
    return []
