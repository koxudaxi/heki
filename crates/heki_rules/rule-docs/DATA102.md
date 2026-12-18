## What it does
Checks for a JSON value hashed or compared where Python merges a boolean with a number. JSON,
YAML 1.2, and TOML keep `true` and `1` apart, but in Python `True == 1 == 1.0` and
`hash(True) == hash(1)`, and `False` equals `0`. The rule is opt-in: enable it with
`--extend-select DATA102` or `extend-select = ["DATA102"]`.

A JSON value is what a call or an attribute declared with `data-value = "json"` in
`[[tool.heki.ecosystem]]` gives, and what the catalog declares the same way (`json.load`,
`json.loads`, `tomllib.load`, `tomllib.loads`, PyYAML's loaders, `orjson.loads`):

```toml
[[tool.heki.ecosystem]]
symbol = "pkg.kinds.Schema.default"   # reading the attribute gives a JSON value
data-value = "json"

[[tool.heki.ecosystem]]
symbol = "pkg.kinds.key"              # its result keeps a JSON value's kind apart
data-key = true
```

While the rule runs, a value of a declared union admitting `bool` and `int` or `float`
(`Scalar: TypeAlias = bool | int | float | str | None`), or a sequence or set of one, counts too.
heki follows the value through assignments, items, values, and subscripts of it (`.get()`,
`.values()`, `.items()`, `next()`, iteration, also in a comprehension or a generator
expression), sequences and dicts built of it (a list, tuple, or dict display, `{**v}`, `list()`,
`zip()`, `enumerate()`, `sorted()`, `append`, a generator yielding it), returns, and the calls of
the project. A tuple
keeps the position of the value apart from its other items: the index `enumerate()` pairs with
an item, the key `.items()` pairs with a value, and the other item of `("chunk", v)` are no JSON
values, also where a function returns, yields, or is handed the tuple. An attribute a row
declares is followed on instances of the class and of its subclasses
(`Sub.model_validate_json(text).enum`), except a subclass that declares or stores the attribute
itself.

The sites are:

- a set or frozenset holding it (a display, `set()`, `frozenset()`, `s.add(v)`), and a dict key
  (a display, `dict()`, `dict.fromkeys()`, `d[v]`, `d[v] = x`).
- `==`, `!=`, `in`, and `not in` against another value, or against `0`, `1`, `True`, or
  `False`, and the equality of sequences holding such values (`(1,) == (True,)`).
- an argument of a function cached by `functools.cache` or `functools.lru_cache` without
  `typed=True`: `f(1)` returns what `f(True)` cached.

A site in the function is reported there, also one in a comprehension or a generator expression
over the value, whatever Python version the project targets. A project function whose parameter
reaches a site is reported where a JSON value is passed to it.

It does not report:

- a union of `int` and `float` only: `1` and `1.0` are one JSON number.
- a comparison with a constant that never merges with a boolean (`v == 200`,
  `v in ("a", "b")`), or with a value whose type holds no boolean and no number (a value
  declared `str` or `bytes`, a module's `frozenset` of strings).
- a value whose kind an `isinstance(v, bool)` or `type(v)` test reads on every path into the
  site, also in the same condition (`isinstance(a, bool) == isinstance(b, bool) and a == b`,
  `type(v) is not int or v != VERSION`). `type(a) is type(b)` counts where it is true and
  `type(v) is not int` where it is false. A test of a list's kind says nothing of its items
  (`True in flags`).
- a value whose type at the site, as declared (`name: str`) or narrowed by `isinstance` or a
  class pattern (`case str() as name`), holds no boolean and no number, or that is compared
  only with values of its own kind (a value narrowed to `bool` compared with `False`).
  `isinstance(v, int)` keeps the booleans, and the items of a list or dict still merge.
- a value a function returns, or passes to a project function, where its type, or the declared
  return type (`-> str | None`), holds no boolean and no number. Such a value is still followed
  to a truthiness test (`DATA103`).
- a value passed through a function declared `data-key = true`, or held beside its type in a
  tuple or list (`(type(v), v)`, `(type(v).__name__, v)`, also as a function returns it): both
  keep the kinds apart.
- a value passed to a call heki cannot resolve, unless what the call returns reaches a site
  (a heuristic report).

## What a report states
A report states that a JSON value, which can be a boolean or a number, reaches a site where
Python merges `true` with `1` or `false` with `0`, so a set loses a member, a dict entry replaces
another, a comparison is true, or a cache returns the result of the other kind.

Its premises:

- **JSON value**: the value is what a declared source gives, or (for this rule) a value of a
  declared union of `bool` and a number, followed through copies, sequences, and project calls;
  a `data-key` function ends it. Open for a value that comes out of a call heki cannot resolve
  (`unresolved-call`).
- **Both kinds**: the value's type at the site holds a boolean or a number, and what it meets
  can hold the other kind: a set, a dict key, or a cache holds any value, and the other side of
  `==`, `!=`, or `in` is not a constant that never merges with a boolean or a value whose type
  holds no boolean and no number. Established.
- **Not kept apart**: no test of the value's kind runs on every path into the site, and no
  `data-key` function or display holding its type took it. Established.

Not part of the claim: whether the data ever holds both `true` and `1` at the site. The rule
reports what the declaration says the value can be.

## Why is this bad?
A schema's `enum: [1, true]` becomes a set of one member, a mapping from tag values to models
keyed by `1` and `true` keeps the last model only, and `const: false` matches `0`. The data is
valid and nothing fails: the wrong member, model, or match shows only in the output.

## Example
```python
import json


def members(path):
    return set(json.loads(path.read_text())["enum"])  # DATA102: `true` and `1` become one member
```

Use instead:
```python
import json


def members(path):
    return {(type(v).__name__, v) for v in json.loads(path.read_text())["enum"]}
```

## Fix safety
No fix is offered: keying by kind changes what the set or mapping holds, and its readers.

## Known limitations
- An attribute declared `data-value` is found on an instance whose class heki knows exactly.
- Iterating a JSON object (`for k in obj`, `obj.keys()`) yields its `str` keys, which heki
  still follows as JSON values.
- A tuple keeps its first four positions apart. An item past them, after a starred element, or
  out of a slice of the tuple is taken as any item of the tuple.
- A dict display keeps no keys apart: of `{"ok": True, "data": v}`, a subscript counts as the
  JSON value whatever its key, `.get()` as no JSON value whatever its key.
- A narrowing in a conditional expression (`v if isinstance(v, str) else None`) is lost where
  its result is used. Returned from a function annotated `-> str | None`, the value is no longer
  followed.
- A value handed to a generator expression is not followed into it when the function makes
  another generator expression (or, before Python 3.12, another comprehension of the same kind):
  heki keeps one summary for both. Such a scope is taken to give back the items of the value,
  as a comprehension selecting them does, and no site inside it is reported.
