# heki

heki (壁, Japanese for "wall") is a static checker for Python, written in Rust. It follows calls
across files and never runs your code. It is made first for applications with `async` code and a
database. With no configuration it reports a blocking call that an `async` function reaches through
other functions, a query sent for each item of a loop, a change to a list that is lost, and more.

📚 [Documentation](https://heki.koxudaxi.dev/) · 🚀 [Getting started](https://heki.koxudaxi.dev/getting-started/) · 📏 [Rules](https://heki.koxudaxi.dev/rules/) · 📜 [Contracts](https://heki.koxudaxi.dev/contracts/) · 🤖 [Coding agents](https://heki.koxudaxi.dev/coding-agents/)

[![PyPI](https://img.shields.io/pypi/v/heki)](https://pypi.org/project/heki/) [![Python versions](https://img.shields.io/pypi/pyversions/heki)](https://pypi.org/project/heki/) [![CI](https://github.com/koxudaxi/heki/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/koxudaxi/heki/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://github.com/koxudaxi/heki/blob/main/LICENSE) [![heki](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/badge/v1.json)](https://github.com/koxudaxi/heki)

heki is one binary with no Python dependencies. Run it in the root of a project:

```console
$ uvx heki check
```

## Example

An `async` function that blocks the event loop, two calls down in another file:

```python
# app/api.py
from app.users import load_name


async def greet(user_id: int) -> str:
    return f"Hello, {load_name(user_id)}"
```

```python
# app/users.py
import requests


def load_name(user_id: int) -> str:
    return fetch_text(f"https://example.com/users/{user_id}/name")


def fetch_text(url: str) -> str:
    return requests.get(url, timeout=5).text
```

And a page that never shows its names, because `list.sort()` returns `None`:

```python
# app/teams.py
def team_page(members: dict[str, int]) -> dict[str, object]:
    names = list(members).sort()
    return {"names": names, "count": len(members)}
```

As of December 2026, Ruff reports neither bug with all its rules selected, and mypy, Pyright,
Pyrefly, and ty report no error. Ruff's `ASYNC210` finds a blocking HTTP call written in the
`async def` itself. `heki check` reports both:

![heki check in a terminal reports EFF101 for an async function that reaches requests.get through two functions of another file, and MUT119 for a sorted list that is lost](https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/example-check.svg)

With no configuration heki shows only exact reports: it has established from the source every
premise of the message. Code that replaces functions at run time is outside its model. Before a rule
runs by default, its reports on 378 projects, and on others kept aside until then, are checked by
hand, and each release checks the ones it adds.
[Rule precision](https://heki.koxudaxi.dev/precision/#how-a-rule-becomes-exact) has the method and
the counts of each rule.

## Gate a pull request

```yaml
# .github/workflows/heki.yml
name: heki
on: pull_request
permissions:
  contents: read
jobs:
  heki:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: koxudaxi/heki@v0.36.0
```

The action fails on a new error in the code a branch changes or in the functions that call it. A
branch that adds the HTTP call to `app/users.py` gets the `EFF101` report at `greet`, in a file it
does not touch. Errors the base had do not fail it, so it needs no baseline. A new suppression
comment (`# heki: ignore`, `# noqa`, `# type: ignore`) fails it too.

Without the action, run `uvx heki==0.36.0 check --since "origin/${GITHUB_BASE_REF}"` after a checkout
with `fetch-depth: 0`. A
[Stop hook](https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code) runs the same check
when a coding agent ends its turn.
[Other CI setups](https://heki.koxudaxi.dev/adoption/#continuous-integration)

Any release can change what heki reports, so pin it in `.pre-commit-config.yaml`:

```yaml
repos:
  - repo: https://github.com/koxudaxi/heki-pre-commit
    rev: v0.36.0
    hooks:
      - id: heki
```

## Set a wall of your own

A contract in `heki.toml` states a rule of your project:

```toml
[[import-boundaries]]
name = "domain does not import web"
importers = ["shop.domain.*"]
forbid-imports = ["shop.web.*"]
message = "return the value and let shop.web render it"
```

import-linter and tach check this rule for `import` statements. With their default settings they
accept `import_module("shop.web.views")` in a function of `shop.domain`. heki reports it as
`IMP201`, with the `message` as the help
([Getting started](https://heki.koxudaxi.dev/getting-started/#set-a-wall-of-your-own) shows the run).
[Contracts](https://heki.koxudaxi.dev/contracts/) lists the other kinds, such as which code may reach the network.

More: [Installation](https://heki.koxudaxi.dev/installation/), [Adopting heki](https://heki.koxudaxi.dev/adoption/),
[Scope and limitations](https://heki.koxudaxi.dev/scope/), [Changelog](https://github.com/koxudaxi/heki/blob/main/CHANGELOG.md),
[MIT license](https://github.com/koxudaxi/heki/blob/main/LICENSE).
