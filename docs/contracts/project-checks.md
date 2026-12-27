# Project checks over heki facts

`heki inspect --project` writes the facts heki knows of every function of the project, and a
project test can read them to check a rule that no contract kind states. The command is a
preview. The fields of its records can still change until the format is frozen as `facts-1`, and
every record names its format in `schema` (now `facts-preview-1`).

## Contract or test

A contract reports at the line, in the editor, in the `heki check` run an agent makes before it
finishes, and in SARIF and GitHub annotations, with its `message` as the fix. A baseline holds
its old reports, and heki warns about its allowances that allow nothing and its entries that match
nothing. A test over the facts has none of this. It fails in the test run with the text of its
assertion, and keeps its own list of today's exceptions.

A wall that should stop a change, made by a person or by an agent, is a contract. A test fits a
check about the declarations themselves (every allowed writer is a method of the store), a table
of what each function may do, or the values passed to a call, which no contract matches.

## The records

```console
$ heki inspect --project > facts.jsonl
$ heki inspect --project src --output facts.jsonl
```

heki writes one JSON object per line for every function, method, lambda, and module body. This is
the record of `Store.reprice` in the [example project](index.md#an-example-project), shown here
over several lines:

```json
{
  "schema": "facts-preview-1",
  "fqn": "shop.core.store.Store.reprice",
  "module": "shop.core.store",
  "qualname": "Store.reprice",
  "path": "shop/core/store.py",
  "line": 18,
  "other_lines": [],
  "reads": {
    "attrs": [
      {
        "class": "shop.core.store.Store",
        "attr": "cache",
        "kind": "direct_attr",
        "class_object": false,
        "through_protocol": false,
        "keys": [],
        "at": {
          "line": 20,
          "column": 9
        }
      }
    ],
    "globals": []
  },
  "writes": {
    "attrs": [
      {
        "class": "shop.core.models.Product",
        "attr": "price",
        "kind": "direct_attr",
        "key": null,
        "fresh": false,
        "direct": true,
        "at": {
          "line": 19,
          "column": 9
        },
        "via": []
      },
      {
        "class": "shop.core.cache.PriceCache",
        "attr": "prices",
        "kind": "container_mut",
        "key": null,
        "fresh": false,
        "direct": false,
        "at": null,
        "via": [
          {
            "callee": "shop.core.cache.PriceCache.invalidate",
            "library": false,
            "candidates": 1,
            "at": {
              "line": 20,
              "column": 9
            }
          }
        ]
      }
    ],
    "globals": []
  },
  "calls": [
    {
      "callee": "shop.core.cache.PriceCache.invalidate",
      "library": false,
      "candidates": 1,
      "at": {
        "line": 20,
        "column": 9
      }
    }
  ],
  "unresolved": []
}
```

`reprice` writes `Product.price` itself (`direct` is true). It also reaches a change of
`PriceCache.prices` through its call of `invalidate` (`direct` is false, and `via` lists the
call).

| Field | Content |
| ----- | ------- |
| `schema` | The format of the record, `facts-preview-1`. |
| `fqn`, `module`, `qualname` | The scope, such as `pkg.mod.Class.method`, `pkg.mod.<module>` for the module body, or `pkg.mod.f.<locals>.<lambda>` for a lambda. A class body runs in the scope that defines the class and has no record of its own. |
| `path`, `line` | The file, relative to the project root, and the line of the `def` or `lambda` (after its decorators), 1 for a module body. |
| `other_lines` | The lines of the other definitions of the same name in the same scope (a property's setter, sibling lambdas, a `def` in each branch of an `if`). heki keeps one set of facts for them, and each fact's `at` says where it is. |
| `reads.attrs` | Its own reads of attributes of project classes, each with `class`, `attr`, `kind` (`direct_attr`, `get_attr`, `has_attr`, `dict_direct`), `class_object` for a read through the class (`Order.KIND`), `through_protocol` for a read through a project protocol that declares the attribute, `keys` for the constant keys it looks up in the mapping the attribute holds (`["a"]` for `obj.extras.get("a")`, empty when it reads no entry, and `null` when it may read any), and `at`. |
| `reads.globals` | Its own reads of names of project modules (`module`, `name`, `at`). These are its own module's globals, the names it imports (at the import and at each use), and names read through a module object (`settings.LIMIT` reads `settings`, then `LIMIT`). |
| `writes.attrs` | The attributes of project classes it writes, each with `class`, `attr`, `kind`, `key` (the constant key of the entry written in the container the attribute holds, as in `obj.extras["init"] = v`), and `fresh` for an object under construction. Its own writes have `direct` true and `at`. A write that the functions it calls make or reach has `direct` false and `via`, the calls of this scope that lead to it, each as in `calls` (a generator's at the place it is iterated). A function a call runs in another process (`ProcessPoolExecutor.submit` or `map`) changes copies there, so its writes are not listed. |
| `writes.globals` | Its own writes of names of project modules, a name it declares `global` and names written through a module object. |
| `calls` | Its own calls, in the order of the code. There is one entry per project function a call may run (`candidates` says how many it may run) and one per library function heki resolves a call to (`library` true, as for `sqlite3.connect` or `builtins.len`). |
| `unresolved` | The attributes it reads, calls, or writes on objects heki cannot tie to a class (`name`, `access` with `read`, `call`, or `write`, and `at`). A name heki cannot read (`setattr(obj, name, v)`) is not listed. |

Every `at` is `{"line": ..., "column": ...}` in the record's file, the column in bytes from 1, as
Python's `ast` counts it from 0. It is the place where the read, write, or call starts, such as
`order` in `order.status = "paid"` or `sqlite3` in `sqlite3.connect(path)`.

- Each list holds the scope's own facts, apart from the `via` of a reached write. To follow a
  call, join the records by `fqn`. The record of the callee holds its own facts.
- A stub beside its module (`m.pyi` next to `m.py`) has records of its own under the same `fqn`,
  with the facts its own file states. Leave out the `.pyi` paths before joining by `fqn`.
- The facts are those the contracts judge, with every access a contract could name kept. A test
  over them is as heuristic as a contract, with the receivers whose class heki guesses included.
- The records come out file by file, in the order `heki check` reads the files. The peak memory
  stays that of `heki check` on the same project, however large the output. A directory among the
  paths is analyzed alone, and a file names its whole project, as for `heki inspect`.
- The exit code is 2 when a file could not be read or parsed. heki names the file on stderr and
  still writes the records of the other files. A project test should fail then, or it would pass
  on a part of the project.

## A test over the records

The example project gets one more module, which opens a database connection that several threads
may share:

```python
# shop/core/db.py
import sqlite3


def connect(path: str) -> sqlite3.Connection:
    return sqlite3.connect(path, check_same_thread=False)
```

This test file checks two rules that no contract states:

```python
# tests/test_heki_facts.py
import ast
import json
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parents[1]


def facts():
    out = subprocess.run(
        ["heki", "inspect", "--project"], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout
    records = map(json.loads, out.splitlines())
    return {r["fqn"]: r for r in records if not r["path"].endswith(".pyi")}


STORE_WRITES = {
    "shop.core.store.Store.pay": {"Order.status"},
    "shop.core.store.Store.reprice": {"Product.price", "PriceCache.prices"},
}


def test_store_methods_write_only_their_attributes():
    for fqn, record in facts().items():
        if record["module"] != "shop.core.store":
            continue
        written = {
            f'{w["class"].rsplit(".", 1)[-1]}.{w["attr"]}'
            for w in record["writes"]["attrs"]
            if not w["fresh"]
        }
        allowed = STORE_WRITES.get(fqn, set())
        assert written <= allowed, (fqn, sorted(written - allowed))


def calls_at(path, at):
    """The calls whose text starts at `at`, more than one in a chain such as `open(p).read()`."""
    tree = ast.parse((ROOT / path).read_text())
    return [
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.Call)
        and (node.lineno, node.col_offset + 1) == (at["line"], at["column"])
    ]


def test_shared_connections_open_only_in_db():
    for record in facts().values():
        for call in record["calls"]:
            if call["callee"] != "sqlite3.connect":
                continue
            for node in calls_at(record["path"], call["at"]):
                shared = [
                    k for k in node.keywords
                    if k.arg == "check_same_thread"
                    and isinstance(k.value, ast.Constant) and k.value.value is False
                ]
                if shared:
                    assert record["module"] == "shop.core.db", (record["fqn"], call["at"])
```

- `test_store_methods_write_only_their_attributes` keeps a table of what each function of
  `shop.core.store` may write, the writes it reaches through its calls included. A function
  missing from the table may write nothing. A write with `fresh` true goes to an object under
  construction, such as `self.conn` in `Store.__init__`, and is left out.
- `test_shared_connections_open_only_in_db` finds every call of `sqlite3.connect` and reads its
  arguments with `ast` at the place the record gives. A connection with `check_same_thread=False`
  is opened only in `shop.core.db`. A call that leaves the argument at its default is not
  checked.

Both tests pass on the example project. A method `refund` in `shop/core/store.py` that sets
`order.total` fails the first. A function in `shop/web/views.py` that calls
`sqlite3.connect(path, check_same_thread=False)` fails the second, with the function and the
place of the call.

`heki` must be on the `PATH` of the test run, for example as a development dependency of the
project (`pip install heki`). `check=True` makes a test fail when heki exits with 2.

## Keeping the test a guardrail

A test over the facts is a guardrail only when CI runs it on every pull request and the test
cannot change without a maintainer's review. Give the test file, its tables, and the CI workflow
that runs it an owner in `CODEOWNERS`, as for `heki.toml`:

```text
# .github/CODEOWNERS
/heki.toml                 @your-org/maintainers
/tests/test_heki_facts.py  @your-org/maintainers
/.github/workflows/        @your-org/maintainers
```

Branch protection must require a review from code owners for this to bind. The
[coding agents guide](../coding-agents.md#architecture-rules-with-agents) shows the whole setup for
a project that agents change.
