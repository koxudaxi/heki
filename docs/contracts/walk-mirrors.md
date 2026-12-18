# Walk mirrors

`walk-mirrors` compares two walks of one loaded document. [Contracts](index.md) lists every kind
and the keys they share.

## `walk-mirrors`

A `walk-mirrors` table names a function that walks a loaded document (the dicts and lists
`json.load`, `yaml.safe_load` or `tomllib.load` return), the **home** walk, and the functions that
must reach the same places of that document, its **mirrors**. `heki check` reports each place the
home reaches that a mirror does not reach, checked by
[`MUT209`](../rules/walk-mirror-misses-place.md).

Use it when two walks of one document live apart, for example a generator and a report that
counts what the generator writes, and a new place in the home must reach the mirror too.

### Example

```python
# pkg/generate.py: the home walk, one model for each schema it writes
def write_model(schema):
    print(schema)


def generate(doc):
    for item in doc.get("paths", {}).values():
        for operation in item.values():
            for response in operation.get("responses", {}).values():
                for media in response.get("content", {}).values():
                    write_model(media["schema"])
                for header in response.get("headers", {}).values():
                    write_model(header["schema"])
```

```python
# pkg/stats.py: must yield every schema generate() writes a model for
def schemas(doc):
    for item in doc.get("paths", {}).values():
        for operation in item.values():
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
`write_model`.

```console
$ heki check --output-format concise
pkg/stats.py:5:29: MUT209 [error, heuristic] `schemas` does not read `headers` of `paths/*/*/responses/*`, which `generate` reads (pkg/generate.py:12) (contract `model-schemas`)
```

A place is written as the keys from the document's root, `*` standing for any key of a map or
any item of a list: `paths/*/*/responses/*` is a response of any status of any method of any
path. The report is at the line where the mirror reads the place above the key it misses.

### Keys

| Key | Default | Meaning |
| --- | ------- | ------- |
| `name` | the home | The contract's name in reports. |
| `home` | required | The home walk: a function, or a [walk table](#walk-tables). |
| `mirrors` | required | The functions (or walk tables) that must each reach what the home reaches. |
| `ends-at` | `[]` | Functions where the home's walk ends, as function patterns or [function tables](advanced.md#function-tables). heki does not follow into them. Only the places the home hands to them, directly or through the functions between, are compared, with the references on the way. Without `ends-at`, every place the home reads is compared. See [Choosing `ends-at`](#choosing-ends-at). |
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
reaches it, and the places each mirror does not read. Check that they are the places your rule is
about before you rely on the table. On the example:

```console
$ heki inspect --walk model-schemas
walk-mirrors `model-schemas`: home `pkg.generate.generate`
2 place(s) compared:
  paths/*/*/responses/*/content/*/schema  pkg/generate.py:11
  paths/*/*/responses/*/headers/*/schema  pkg/generate.py:13
mirror `pkg.stats.schemas`: 1 place(s) not read
  paths/*/*/responses/*/headers  pkg/generate.py:12
```

### What counts as reaching a place

A function reaches a place when it reads it: `d["k"]`, `d.get("k")`, `"k" in d`, a `for` loop or
`.items()`, `.values()`, `.keys()`, `len(d)`. It also reaches what every project function it calls
reads with the values it hands it, in any module, a generator it iterates among them.

A mirror that iterates a map (`*`) reaches every key of it. A mirror walk that calls itself at a
place (a recursive walk) reaches everything below that place.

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
- Which branch runs for a given document: conditions on anything but the constants of `arguments`
  are taken both ways.
- What a walk does at a place (convert it, count it, copy it): only whether it reads it.
- A mirror that reaches more places than the home (an index that also reads examples): write that
  table the other way round, the over-reaching walk as the home.
- A walk that reaches code heki does not follow to the end (a variable holding more values than
  heki tracks): heki compares nothing for its table, and `heki inspect --walk` says so.
