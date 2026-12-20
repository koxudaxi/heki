# Walk mirrors

`walk-mirrors` compares two walks of one loaded document. [Contracts](index.md) lists every kind
and the keys they share.

## `walk-mirrors`

A `walk-mirrors` table names a function that walks a loaded document (the dicts and lists
`json.load`, `yaml.safe_load` or `tomllib.load` return), the **home** walk, and the functions that
must reach the same places of that document, its **mirrors**. `heki check` reports each place the
home reaches that a mirror does not reach, and each [filter](#filters) the home applies on the way
that the mirror does not apply there, checked by
[`MUT209`](../rules/walk-mirror-misses-place.md).

Use it when two walks of one document live apart, for example a generator and a report that
counts what the generator writes, and a new place or a new filter in the home must reach the
mirror too.

### Example

```python
# pkg/generate.py: the home walk, one model for each schema it writes
METHODS = frozenset({"get", "put", "post", "delete", "patch", "query"})


def write_model(schema):
    print(schema)


def generate(doc):
    for path, item in doc.get("paths", {}).items():
        if path.startswith("x-"):
            continue
        for method, operation in item.items():
            if method not in METHODS:
                continue
            for response in operation.get("responses", {}).values():
                for media in response.get("content", {}).values():
                    write_model(media["schema"])
                for header in response.get("headers", {}).values():
                    write_model(header["schema"])
```

```python
# pkg/stats.py: must yield every schema generate() writes a model for
from pkg.generate import METHODS


def schemas(doc):
    for item in doc.get("paths", {}).values():
        for method, operation in item.items():
            if method in METHODS:
                for response in operation.get("responses", {}).values():
                    for media in response.get("content", {}).values():
                        yield media["schema"]
```

```toml
[[tool.heki.walk-mirrors]]
name = "model-schemas"
home = "pkg.generate.generate"
mirrors = ["pkg.stats.schemas"]
ends-at = ["pkg.generate.write_model"]
message = "Read every schema generate() writes a model for."
```

Plain reading: `schemas` must read every place of the document that `generate` hands to
`write_model`, and must skip the same keys on the way.

```console
$ heki check --output-format concise
pkg/stats.py:6:17: MUT209 [error, heuristic] `schemas` iterates `paths` without the filter `generate` applies there: `path.startswith("x-")` (pkg/generate.py:11) (contract `model-schemas`)
pkg/stats.py:9:33: MUT209 [error, heuristic] `schemas` does not read `headers` of `paths/*/*/responses/*`, which `generate` reads (pkg/generate.py:19) (contract `model-schemas`)
```

A place is written as the keys from the document's root, `*` standing for any key of a map or
any item of a list: `paths/*/*/responses/*` is a response of any status of any method of any
path. A place report is at the line where the mirror reads the place above the key it misses, a
filter report where the mirror reads the keys or items the filter decides on.

### Keys

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | the home | The contract's name in reports. |
| `home` | required | The home walk: a function, or a [walk table](#walk-tables). |
| `mirrors` | required | The functions (or walk tables) that must each reach what the home reaches. |
| `ends-at` | `[]` | Functions where the home's walk ends, as function patterns or [function tables](advanced.md#function-tables). heki does not follow into them. Only the places the home hands to them, directly or through the functions between, are compared, with the filters and references on the way. Without `ends-at`, every place the home reads is compared. See [Choosing `ends-at`](#choosing-ends-at). |
| `ignore` | `[]` | Places a mirror leaves out on purpose, each a list of keys (`["paths", "*", "*", "servers"]`). A place ignores everything below it. |
| `message` | none | The help of every report. |
| `fail` | `true` | As for every contract. |

### Choosing `ends-at`

List every function the home hands a place to that you want compared: in a generator, each
function that receives a schema to write a model for. heki follows the home into every function
you leave out, and a place is compared only where it reaches a function you list. Read the home
from the top and note each call that receives a part of the document and does the work you care
about (parsing, writing, counting) rather than walking further: those are the ends. A function
the home reaches only through other calls is an end all the same. End where the thing your rule
names is handed over: for "every schema", the functions that receive a schema, not the one that
receives the operation holding it.

### Listing the places (`heki inspect --walk`)

`heki inspect --walk NAME` lists the places a table compares, each with the home's line that
reaches it, the filters it compares, each with the place it tests, and what each mirror does not
read or apply. Check that they are the places your rule is about before you rely on the table. On
the example:

```console
$ heki inspect --walk model-schemas
walk-mirrors `model-schemas`: home `pkg.generate.generate`
2 place(s) compared:
  paths/*/*/responses/*/content/*/schema  pkg/generate.py:18
  paths/*/*/responses/*/headers/*/schema  pkg/generate.py:20
2 filter(s) compared:
  paths/*    path.startswith("x-")  pkg/generate.py:11
  paths/*/*  method not in METHODS  pkg/generate.py:14
mirror `pkg.stats.schemas`: 1 place(s) not read, 1 filter(s) not applied
  paths/*/*/responses/*/headers  pkg/generate.py:19
  paths/*  path.startswith("x-")  pkg/generate.py:11
```

### What counts as reaching a place

A function reaches a place when it reads it: `d["k"]`, `d.get("k")`, `"k" in d`, a `for` loop or
`.items()`, `.values()`, `.keys()`, `len(d)`. It also reaches what every project function it calls
reads with the values it hands it, in any module, a generator it iterates among them.

A mirror that iterates a map (`*`) reaches every key of it. A mirror walk that calls itself at a
place (a recursive walk) reaches everything below that place.

Where a walk tests a key equal to a string (`if key == "components":`, `case "components":`), the
code that runs only then reads the place of that key, not of any key.

### Filters

A filter is a test that decides which keys or items of a `*` step the walk goes on with: a
condition whose branch skips the item (`continue`, `return`) or leads to the reads, a condition
of a comprehension, or a project function called on the key or the item
(`if is_extension(key): continue`). heki compares the filters the home applies on the way to the
places it compares, where the mirror iterates the same keys or items:

- Two tests are the same when they make the same literal test (`key.startswith("x-")`,
  `item.get("in") == "header"`), or call the same function with the same constant arguments.
- A function that only returns a test of what it is handed (`return key.startswith("x-")`) is
  compared by that test.
- A function that does nothing but return the result of one call (`return is_extension(key)`,
  `return not self._skip(key)`) is that call, through any number of such functions. Two walks
  testing the result of the same call with the same arguments make the same filter.
- A test of membership (`key in METHODS`, `key in ("get", "put")`) is compared by its members: a
  constant of another name with the same members, or with more, is the same filter. One with
  fewer members is reported with the members it lacks, at the mirror's test:

```python
# pkg/stats.py: a copy of the methods without "query"
HTTP_METHODS = ("get", "put", "post", "delete", "patch")


def schemas(doc):
    for path, item in doc.get("paths", {}).items():
        if path.startswith("x-"):
            continue
        for method, operation in item.items():
            if method in HTTP_METHODS:
                for response in operation.get("responses", {}).values():
                    for media in response.get("content", {}).values():
                        yield media["schema"]
                    for header in response.get("headers", {}).values():
                        yield header["schema"]
```

```console
$ heki check --output-format concise
pkg/stats.py:10:16: MUT209 [error, heuristic] `schemas` tests `paths/*/*` with `method in HTTP_METHODS`, `generate` with `method not in METHODS` (pkg/generate.py:14): `query` is missing (contract `model-schemas`)
```

The tests a mirror makes of one place count together, whatever joins them: `method != "get" and
method != "post"`, or two `if` statements, make `method not in ("get", "post")`, and
`name.startswith("x-") or name.startswith("X-")` makes `name.startswith(("x-", "X-"))`.

These are no filters: a test whose branch only raises (validation), and a test of a value's type
(`isinstance(value, dict)`), which only lets through values of the shape the walk reads. The other
tests of its condition are (`key.startswith("x-")` in `not key.startswith("x-") or
isinstance(value, dict)`). No filter is compared at or below a place the mirror does not read.

### References

A `$ref` the home follows on the way to a place it reaches is part of the walk: the mirror must
read `$ref` there too. The object a reference names is the object at its own place, not a place
below the reference: heki does not follow a call that is handed the value of a `$ref`.

### Walk tables

A string names a function whose first parameter (after `self`) holds the root of the document. A
function without one is a configuration error. A walk table says more:

```toml
home = { function = "pkg.parser.Parser.walk_paths", document = "items", at = ["paths"], arguments = { scope = "paths" } }
mirrors = [{ function = "pkg.report.measure", arguments = { kind = "openapi", scopes = ["api"] } }]
```

| Key | Meaning |
| --- | ------- |
| `function` | The function. |
| `document` | The parameter that holds the document (default: the first one). |
| `at` | The place of the document that parameter holds, as a list of keys (default: the root). |
| `arguments` | Constants the function is called with, when one function walks in several ways and one of them is meant (`kind = "openapi"`). A list stands for a set. A parameter left out has its default when it has one. One without a default may hold any value, so heki takes every branch it decides. |

### What it does not see

- A document held in an attribute (`self.raw`) rather than handed down as a value.
- A model validated from a place (`Operation.model_validate(raw).responses`), a list or a set
  filled with places, and a function handed in as a value (a bound method, `functools.partial`,
  a nested function).
- Which key a constant of the module or a table holds (`node[PATHS]`, `node[MEMBERS[role]]`): such
  a walk reaches every key there.
- A test of membership in a set handed in (`if key in kinds:`), which is no filter, and the
  members of a set heki cannot read: a constant of the module that is not a display of literals,
  a display holding another value (a constant of the module, a name unpacked or bound again in a
  branch or a loop, `*extra`), and a list or a set the function adds another value to
  (`kinds.extend(more)`). A mirror's test of membership in such a set is the same filter as any
  other. The home's is compared by the literals the display starts with, and is no filter
  when the display holds another value or joins another (`BASE | {"x"}`). A mirror's set counts
  the literals the function adds to it before the test (`add`, `append`, `extend` or `+=` with a
  display) and leaves out those `-` takes away with a display (`{1, 2, 3} - {3}`). What a
  function the set is handed to adds, and what `discard` or `remove` takes away, is not seen.
- Whether a test is of a key, of its item, or of a changed copy of the key (`key.lower()`,
  `key.strip()`): they have one place, so `is_extension(key.lower())` in the home and
  `is_extension(key)` in the mirror are the same filter.
- Which object a method runs on: two objects of one class count as the same one, so when `walk`
  and `audit` both skip the keys `self.excluded(key)` selects, `Policy("_").walk(doc)` in the
  home and `Policy(".").audit(doc)` in the mirror make the same filter.
- What else a function returns beside the tests heki reads in it
  (`return is_extension(key) and len(key) > 2`). So when the home tests through a function that
  only returns another one's result (`def skip(key): return is_extension(key)`), a mirror that
  writes the test of `is_extension` out is reported. Call one of the functions in both walks.
- A function that does more than return one call (`return bool(is_extension(key))`, a branch, a
  changed argument), and a call that may run several functions (a method a subclass overrides, a
  function defined once per version): they are not followed to the call they return.
- A call with an argument heki does not know: a module's constant, a function taking `*args` or
  `**kwargs`, or a method of an object that is not the walk's own `self`. It is not compared with
  another call of the function.
- Whether a filter keeps or skips the items it selects: `key == "get"` and `key != "get"`, `and`
  and `or`, are the same filter.
- Which branch runs for a given document: conditions on anything but the constants of `arguments`
  are taken both ways. A value heki cannot read that a call hands to a parameter with a default
  counts as that default, so only the branch of the default is followed.
- What a walk does at a place (convert it, count it, copy it): only whether it reads it.
- A mirror that reaches more places than the home (an index that also reads examples): write that
  table the other way round, the over-reaching walk as the home.
- A walk that reaches code heki does not follow to the end (a variable holding more values than
  heki tracks): heki compares nothing for its table, and `heki inspect --walk` says so.
