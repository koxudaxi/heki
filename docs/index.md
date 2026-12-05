# heki

<p align="center">
  <img src="assets/heki-banner.png" alt="The heki banner, a snake in front of a brick wall" width="480">
</p>

heki (壁, Japanese for "wall") is a static checker for Python, written in Rust. It follows calls
across files to find shared state changed in place, database queries in loops, and blocking calls
in `async` code, and it enforces the boundaries your project declares. It runs alongside Ruff and
your type checker (mypy, Pyright, Pyrefly, or ty), and never runs your code.

<p><a class="md-button md-button--primary" href="getting-started/">Quickstart</a> <a class="md-button" href="rules/">Rules</a> <a class="md-button" href="configuration/#contracts">Contracts</a> <a class="md-button" href="coding-agents/">Coding Agents</a></p>

## Highlights

- [Bugs found with no configuration](rules/index.md)
  - heki reports cached results changed in place, database queries and new clients in loops, blocking calls in `async` code, and locks taken again while held.
- [Default rules report only what they prove](precision.md#certifications)
  - Every report of the default rules on 378 packages and a holdout of 100 more was checked by hand, and none was false.
- [Fixes that keep behavior](fixes.md)
  - `heki check --fix` rewrites code only when it proves that the results, the calls into other code, and the changes to shared objects stay the same.
- [A single fast binary](installation.md)
  - It has no Python dependencies and checks a 100,000-line project in a few seconds. A run over unchanged files prints its [cached result](configuration.md#the-cache).
- [CI, editors, and coding agents](coding-agents.md)
  - It runs in CI, in editors through its LSP server, and for coding agents as JSON. In [our agent runs](coding-agents.md#what-agents-did-with-heki-measurements), it found an N+1 query that had passed the tests, Ruff, and strict mypy.
- [Optional contracts](contracts/index.md)
  - Contracts in `heki.toml` say who may change, read, or call what, where I/O may happen, and which imports are allowed.

## Quick start

```console
$ uvx heki check     # check the project in its root, with no install and no configuration
$ uvx heki init      # write heki.toml and a Ratchet baseline, and set up coding agents if you ask
```

The baseline holds today's reports, so only new ones fail. heki is pre-release, so pin the version
in CI with `uvx heki==0.20.0 check`. The release notes list every change, and
[Adopting heki](adoption.md#before-10) says what to do before 1.0.
[Getting started](getting-started.md) reads a diagnostic and applies a fix, and
[Installation](installation.md) lists the other ways to install heki.

## Example

```python
# app/config.py
from functools import lru_cache


@lru_cache(maxsize=64)
def base_headers(region: str) -> dict[str, str]:
    return {"Accept": "application/json", "X-Region": region}
```

```python
# app/api.py
from app.config import base_headers


def request_headers(region: str, token: str) -> dict[str, str]:
    headers = base_headers(region)
    headers["Authorization"] = f"Bearer {token}"
    return headers
```

Each file looks fine on its own, and the types are right. But `lru_cache` hands the same dict to every call with the same `region`, and `request_headers` writes a token into it, so a later caller of `base_headers` for that region sends the token of whoever called `request_headers` last.

Both files pass Ruff and strict type checking (mypy, Pyright, Pyrefly, and ty). `heki check`
reports `MUT114`.

![heki check in a terminal reports MUT114, with no configuration, for a dict that an lru_cache function returned and another file changes in place](assets/example-check.svg)

## Why heki

Every Python project has unwritten rules that have nothing to do with its logic, and linters and
type checkers cannot catch some of them. I am embarrassed to say that bugs with locks, `async` code,
and threads have caused outages in production projects I have worked on. To avoid making the same
mistakes again, I watched for them as I wrote code, checked for them in every review, and maintained
a lot of AST-based scripts and unit tests.

Having AI write the code did not solve this. An AI reviewer can point out some of these bugs, but
the review rounds still pile up, and these problems should be fixed before a commit in the first
place. An LLM does not always follow rules written in natural language, and the more rules there
are, the more context they take up. I built heki to catch these problems before a commit
([Why heki exists](philosophy.md#why-heki-exists)).

## Contracts (optional)

Contracts are rules only your project knows, and heki enforces them through helpers and aliases.
This one lets only the functions in `app.store` change `Order.items`.

```toml
[[write-owners]]
name = "order-store"
targets = ["app.models.Order.items"]
allowed-writers = ["app.store.*"]
message = "change Order.items through app.store"
fail = true
```

A write through a helper in another file is then reported as `MUT201` ([the whole example](ownership.md#only-the-store-changes-the-order)). [Contracts](contracts/index.md) describes all eight contract tables.

[Scope and limitations](scope.md) · [Design philosophy](philosophy.md) · [Changelog](https://github.com/koxudaxi/heki/blob/main/CHANGELOG.md)
