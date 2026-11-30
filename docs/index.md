# heki

<p align="center">
  <img src="assets/heki-banner.png" alt="The heki banner, a snake in front of a brick wall" width="480">
</p>

heki (壁, Japanese for "wall") is a static checker for Python, written in Rust. It follows calls
across files to find shared state changed in place, database queries in loops, and blocking calls
in `async` code, and it enforces the boundaries your project declares. It never runs your code.

<p><a class="md-button md-button--primary" href="getting-started/">Quickstart</a> <a class="md-button" href="rules/">Rules</a> <a class="md-button" href="configuration/#contracts">Contracts</a> <a class="md-button" href="coding-agents/">Coding Agents</a></p>

## Highlights

- With no configuration, heki reports a dict that an `lru_cache` function returned and another file changes in place, a read-only argument changed by a helper, a database query or a new client on every loop iteration, a blocking call in `async` code, and a lock taken again while it is held ([Rules](rules/index.md)).
- The rules that run by default report only what they prove. Every report they made on 378 packages (about 30.75 million lines) and on a frozen holdout of 100 more was checked by hand, and none was a false claim ([Rule precision](precision.md#certifications)).
- `heki check --fix` applies a rewrite only when it proves that the program behaves the same under CPython's semantics ([Fixes and safety](fixes.md)).
- heki is a single binary with no Python dependencies, and it checks a 100,000-line project in a few seconds.
- It runs in CI with a Ratchet baseline, in editors through its LSP server, and for coding agents with JSON output. In our runs, an agent's edit passed the tests, Ruff, and strict mypy and still sent one SQL query per item through a helper, and every agent that wrote it rewrote it after heki's report ([the measurements](coding-agents.md#what-agents-did-with-heki-measurements)).
- Optional contracts in `heki.toml` say who may change, read, or call what, where I/O may happen, and which imports are allowed ([Contracts](configuration.md#contracts)).

## Quick start

```console
$ uvx heki check     # check the project in its root, with no install and no configuration
$ uvx heki init      # write heki.toml and a Ratchet baseline, and set up coding agents if you ask
```

The baseline holds today's reports, so only new ones fail. heki is pre-release, so pin the version
in CI with `uvx heki==0.13.0 check`. The release notes list every change, and
[Adopting heki](adoption.md#stability-on-the-way-to-10) says what stays stable until 1.0.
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

Each file looks fine on its own, and the types are right. But `lru_cache` hands the same dict to
every call with the same `region`, and `request_headers` writes a token into it, so a later caller
of `base_headers` for that region sends the token of whoever called `request_headers` last.

Both files pass Ruff, and mypy, Pyright, Pyrefly, and ty in strict mode (`mypy --strict`,
Pyright's `strict`, Pyrefly's `strict` preset, every ty rule as an error). Ruff with every rule on
asks only for docstrings, copyright lines, and an `__init__.py`. `heki check` reports `MUT114`.

![heki check in a terminal reports MUT114, with no configuration, for a dict that an lru_cache function returned and another file changes in place](assets/example-check.svg)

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

A write through a helper in another file is then reported as `MUT201` ([the whole example](ownership.md#only-the-store-changes-the-order)).
[Contracts](configuration.md#contracts) describes all eight contract tables.

[Scope and limitations](scope.md) · [Design philosophy](philosophy.md) · [Changelog](https://github.com/koxudaxi/heki/blob/main/CHANGELOG.md)
