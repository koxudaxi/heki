## What it does
Checks for a truthiness test of a JSON value that can be a meaningful falsy value: `if v`,
`not v`, `v or d`, `v and ...`, a conditional expression, and `bool(v)`. A JSON `false`, `0`,
`0.0`, or `""` is a value the data states, but the test reads it as absent. The rule is opt-in:
enable it with `--extend-select DATA103` or `extend-select = ["DATA103"]`.

A JSON value is what a call or an attribute declared with `data-value = "json"` in
`[[tool.heki.ecosystem]]` gives, and what the catalog declares the same way (`json.load`,
`json.loads`, `tomllib.load`, `tomllib.loads`, PyYAML's loaders, `orjson.loads`), followed as
`DATA102` follows it. A project function whose parameter reaches a test is reported where a JSON
value is passed to it.

It does not report:

- an attribute declared as a container (`enum: list[Any]`): its truthiness tests emptiness, as
  meant. Its items are not reported either.
- a value that is a container or `None` at the test, as declared (`union: Sequence[Any]`) or
  narrowed by `isinstance(v, list)`, a class pattern, or a sequence or mapping pattern
  (`case [*_] as union: bool(union)`). A value narrowed to `str` is still reported: `""` is
  falsy.
- an `is None` test, and `in` on the mapping.
- a value of a declared union of `bool` and a number that no row declares a JSON value.
- the result of a call heki cannot resolve, handed a JSON value.

## What a report states
A report states that a JSON value whose declaration does not say it is a container is tested
for truthiness, so a `false`, `0`, or `""` the data holds takes the branch an absent value
takes.

Its premises:

- **JSON value**: the value is what a declared source gives, followed through copies, sequences,
  and project calls; a `data-key` function ends it. Established.
- **Falsy scalar**: neither the declaration nor a test before the site says the value is a
  container, so a falsy scalar is a value it can hold, and the test is a truthiness test.
  Established.

Not part of the claim: whether the data ever holds a falsy value there.

## Why is this bad?
`default: false` in a schema is a default; `if schema.default:` writes no default for it, and the
generated field becomes required. The same holds for `0` and `""`. Nothing fails: the output
silently drops the value.

## Example
```python
def write_default(schema: Schema) -> str:
    return f" = {schema.default!r}" if schema.default else ""  # DATA103: `false` is written as no default
```

Use instead:
```python
def write_default(schema: Schema) -> str:
    return "" if schema.default is None else f" = {schema.default!r}"
```

## Fix safety
No fix is offered: whether an absent value is `None` or a missing key depends on how the value
was read.

## Known limitations
- An attribute declared `data-value` is found on an instance whose class heki knows exactly.
