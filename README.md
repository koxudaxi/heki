# heki

<p align="center">
  <img src="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/heki-banner.png" alt="The heki banner, a snake in front of a brick wall" width="480">
</p>

heki (壁, Japanese for "wall") is a static checker for Python that follows calls, values and imports
across files. Run it next to Ruff, which checks one file at a time, and a type checker, which checks
types and signatures. heki reports the bugs that take two files to see and the changes that cross a
boundary your project declares. It is written in Rust, never runs your code, and checks a
100,000-line project in about a second.

`uvx heki check` needs no configuration. `heki check --since origin/main` fails a pull request only
on what it adds: a new bug across files, a crossed boundary, or a comment that silences heki.

📚 [Documentation](https://heki.koxudaxi.dev/) · 🚀 [Getting started](https://heki.koxudaxi.dev/getting-started/) · 📏 [Rules](https://heki.koxudaxi.dev/rules/) · 📜 [Contracts](https://heki.koxudaxi.dev/contracts/) · 🤖 [Coding agents](https://heki.koxudaxi.dev/coding-agents/)

[![PyPI](https://img.shields.io/pypi/v/heki)](https://pypi.org/project/heki/) [![Python versions](https://img.shields.io/pypi/pyversions/heki)](https://pypi.org/project/heki/) [![CI](https://github.com/koxudaxi/heki/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/koxudaxi/heki/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://github.com/koxudaxi/heki/blob/main/LICENSE) [![heki](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/badge/v1.json)](https://github.com/koxudaxi/heki)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/layers-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/layers-light.svg">
    <img src="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/layers-light.svg" alt="Three nested frames: heki (the whole project: cross-file effects, state ownership, and project walls) around type checkers (types and signatures) around Ruff (single file)" width="720">
  </picture>
</p>

## What it finds

### A cached result changed in another file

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

Each file looks fine on its own, and the types are right. `lru_cache` hands the same dict to every call with the same `region`, and `request_headers` writes a token into it, so a later caller of `base_headers` for that region sends the token of whoever called `request_headers` last.

Both files pass Ruff and strict type checking (mypy, Pyright, Pyrefly, and ty). `heki check`
reports `MUT114`, with no configuration.

![heki check in a terminal reports MUT114, with no configuration, for a dict that an lru_cache function returned and another file changes in place](https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/example-check.svg)

### A blocked event loop behind a helper

```python
# app/rates.py
import requests


def exchange_rate(currency: str) -> float:
    reply = requests.get(f"https://rates.example/{currency}", timeout=5)
    return reply.json()["rate"]
```

```python
# app/checkout.py
from app.rates import exchange_rate


async def total(amount: float, currency: str) -> float:
    return amount * exchange_rate(currency)
```

`total` waits for the reply on the event loop, so every other task of the service waits with it.
Nothing in `app/checkout.py` says so. `heki check` follows the call:

```console
$ heki check
app/checkout.py:6:21: EFF101 (async-blocking-call) [error] `app.rates.exchange_rate` always runs the waiting call `requests.get` on the event loop (1 call down, on every path)
  |
6 |     return amount * exchange_rate(currency)
  |                     ^
  = related: app/checkout.py:6:21: `total` calls `app.rates.exchange_rate`
  = related: app/rates.py:6:13: `exchange_rate` calls `requests.get`
  = help: offload it with `asyncio.to_thread`, or use an async client
```

### A pull request that crosses a boundary and silences the type checker

This project keeps its domain package free of the web layer, and denies the suppression comments of
every tool:

```toml
# heki.toml
[lint]
inline-suppressions = { deny = "all" }

[[import-boundaries]]
name = "domain without web"
importers = ["app.domain.*"]
forbid-imports = ["app.web.*"]
message = "Pass what the domain needs in as an argument."
```

A pull request, written by a person or a coding agent, adds a function to `app/domain/orders.py`:

```python
# app/domain/orders.py
from app.web.session import current_user


def price(amount: float) -> float:
    return amount * 1.1


def label(amount: float) -> str:
    return current_user() + price(amount)  # type: ignore
```

The type checker is quiet. `heki check --since` fails:

```console
$ heki check --since origin/main
app/domain/orders.py:2:29: IMP201 (import-boundary-violation) [error] `<module>` imports `app.web.session.current_user` while `app.domain.orders` loads, a forbidden import of `domain without web`
  |
2 | from app.web.session import current_user
  |                             ^
  = help: Pass what the domain needs in as an argument.

app/domain/orders.py:10:44: inline-suppression (inline-suppressions) [error] `# type: ignore` suppresses type checker errors inline
   |
10 |     return current_user() + price(amount)  # type: ignore
   |                                            ^
  = help: fix the type error, or ask a maintainer to allow this comment in `lint.inline-suppressions`
```

## Quick start

heki is one binary with no Python dependencies, so `uvx` runs it with no install. Run it in the root
of a project:

```console
$ uvx heki check
```

Its default rules report only [what heki establishes](https://heki.koxudaxi.dev/precision/#certifications) under its static Python model. Every report they gave on 378 packages and a holdout of 100 more was checked by hand, and none was false. So a report can fail CI, a commit, or a coding agent's turn.

Then pick one of two ways to keep it running. Many projects start with the first and add the second.

### Check what a pull request adds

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
      - uses: koxudaxi/heki@v0.42.0
```

It needs no baseline and no configuration. heki compares the project with the base of the pull
request and fails on what is new: a bug across files, also in a file the change did not touch, and a
comment that silences heki, such as `# heki: ignore`. Old problems do not fail it.
`uvx heki check --since origin/main` runs the same check on your machine. To fail on a new
`# type: ignore` or `# noqa: F401` too, set
[`inline-suppressions = { deny = "all" }`](https://heki.koxudaxi.dev/configuration/#denying-inline-suppressions).

### Check the whole repository

```console
$ uvx heki init --contracts high
$ uvx heki check
```

`heki init` writes a short `heki.toml` with at most three contracts the code already keeps: import
[walls](#walls-from-the-code) first, and with fewer than three of them, one on who writes a shared
attribute. It records today's reports in a Ratchet baseline. From then on `heki check` fails on a new
bug across files, a broken contract, and a new comment that silences heki. Look over `heki.toml`
before you commit it. Each contract is a decision once you keep it.

For a coding agent, this command also writes the heki section of `AGENTS.md` and installs the
[Agent Skill](https://heki.koxudaxi.dev/coding-agents/#agent-skill-experimental) (experimental). It
denies the suppression comments of every tool, so that a new `# type: ignore` or `# noqa` fails
`heki check` too:

```console
$ uvx heki init --yes --contracts high --agents-md --skill claude-code
```

A first run on mature code often reports nothing. `heki recommend` (experimental) then shows, on one screen, the rules that would find bugs here, the walls the code keeps, and the parameters that can be typed read-only. `heki check --fix` rewrites code only when it proves that the results, the calls into other code, and the changes to shared objects stay the same ([Fixes](https://heki.koxudaxi.dev/fixes/)).

## Walls from the code

A contract is a table in `heki.toml`. This one, from the example project of
[Contracts](https://heki.koxudaxi.dev/contracts/), lets only `UnitOfWork.commit` call `commit()` on
a `sqlite3` connection.

```toml
[[call-owners]]
name = "commit"
targets = ["sqlite3.Connection.commit"]
allowed-callers = ["shop.core.store.UnitOfWork.commit"]
message = "Commit only through UnitOfWork.commit()."
```

`heki check` then reports `MUT204` for the view `save` in `shop/web/views.py`, which calls
`conn.commit()` itself, shows the `message` as the help of the report, and exits with 1.
[Contracts](https://heki.koxudaxi.dev/contracts/) describes every kind of contract.

`heki init --contracts high` enables the import walls it finds in the package structure, such as
"in `app`, only `app.main` may import `app.api`". With fewer than three, it adds one contract on who
may write a shared attribute. `heki recommend --all` lists the other
contracts the code keeps today, with the evidence for each. Give `heki.toml` an owner in
`CODEOWNERS`, so that a maintainer reviews every change to a wall.

## In CI, pre-commit, and coding agents

heki is pre-release, so pin the version: `uvx heki==0.42.0 check`, the tag of the action, and `rev`
in the pre-commit hook. `uv tool install heki`, `pipx install heki`, or `pip install heki` installs
it, and the prebuilt wheels for Linux, macOS, and Windows need no Rust toolchain
([Installation](https://heki.koxudaxi.dev/installation/)).

```yaml
# .pre-commit-config.yaml
repos:
  - repo: https://github.com/koxudaxi/heki-pre-commit
    rev: v0.42.0
    hooks:
      - id: heki
```

- In [CI](https://heki.koxudaxi.dev/adoption/#continuous-integration), `uses: koxudaxi/heki@v0.42.0` runs `heki check --since` on a pull request, which needs no baseline. A project with a baseline runs `uvx heki==0.42.0 check` to check the whole repository.
- The [pre-commit hook](https://heki.koxudaxi.dev/adoption/#pre-commit) fails a commit on the reports in the staged files and on those whose call chain reaches them.
- A coding agent runs `heki check` once before it ends its turn, through a [Stop hook](https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code) or the lines `heki init --agents-md` writes, and reads the help of a report as the fix to make. [Coding agents](https://heki.koxudaxi.dev/coding-agents/#the-whole-setup-end-to-end) shows the whole setup.
- Editors show the reports through heki's [language server](https://heki.koxudaxi.dev/lsp/), and programs read them as JSON (`--output-format json`).

Later runs reuse the [cache](https://heki.koxudaxi.dev/configuration/#the-cache) and analyze again
only the changed files and the files they reach. heki is pre-1.0 and can change in any release. The
release notes say how to upgrade, and `heki baseline upgrade` moves a Ratchet baseline to the new
release. [Adopting heki](https://heki.koxudaxi.dev/adoption/) covers baselines and CI.

## Where heki fits

### With no configuration

| If you know | It gives you | heki adds, with no configuration |
| --- | --- | --- |
| Ruff | style and syntax, one file at a time | what a call does across files |
| mypy, Pyright, Pyrefly, ty | declared types | parameters typed read-only changed through helpers |
| Tests, profilers, monitoring | problems on the paths that ran | `async def` reaching blocking calls, queries and new clients in loops, and locks taken again while held, before the code runs |
| Borrowing (Rust) | a shared borrow cannot change the value | a shared cached result changed in place by its caller |

### With heki.toml

Each of these takes a contract. `heki init` finds import walls in the code, and you declare the rest.

| If you know | It gives you | heki adds, with `heki.toml` |
| --- | --- | --- |
| tach, import-linter | which module may import which | writes, calls, and I/O that cross a layer even through allowed imports (a contract) |
| Code review, `AGENTS.md` | rules people and agents have to remember | the same rules, checked on every run (contracts) |
| Ownership (Rust) | one owner decides who may change a value | who may change, read, or call what (a contract) |
| Haskell IO, Effect-TS | the type marks the functions that do I/O | any scope you mark pure, checked for I/O through helpers without rewriting your code (a contract) |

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
([Why heki exists](https://heki.koxudaxi.dev/philosophy/#why-heki-exists)).

heki grew out of [datamodel-code-generator](https://github.com/datamodel-code-generator/datamodel-code-generator),
where heki contracts have replaced a 929-line architecture checker.

## Documentation

The documentation is at [heki.koxudaxi.dev](https://heki.koxudaxi.dev/), with an index for language models at [llms.txt](https://heki.koxudaxi.dev/llms.txt).

- [Getting started](https://heki.koxudaxi.dev/getting-started/) runs heki on a project, sets it up with `heki init`, and reads a diagnostic.
- [Contracts](https://heki.koxudaxi.dev/contracts/) describes each kind of contract on one example project.
- [Coding agents](https://heki.koxudaxi.dev/coding-agents/) sets up the Stop hook, the `AGENTS.md` section, and the Agent Skill.
- [Adopting heki](https://heki.koxudaxi.dev/adoption/) covers baselines, pre-commit, and CI.
- [Rules](https://heki.koxudaxi.dev/rules/) lists every rule, and [Rule precision](https://heki.koxudaxi.dev/precision/) says when a report is exact and how the default rules were checked.
- [Configuration](https://heki.koxudaxi.dev/configuration/) and the [CLI reference](https://heki.koxudaxi.dev/cli-reference/) list every key and option.
- [Agent evaluation](https://heki.koxudaxi.dev/agent-evaluation/) describes an experiment with coding agents that were given a project's rules as prose and as contracts.
- [Design philosophy](https://heki.koxudaxi.dev/philosophy/) says why heki works the way it does and where its name comes from.

The [Changelog](https://github.com/koxudaxi/heki/blob/main/CHANGELOG.md) lists every release. heki is licensed under the [MIT license](https://github.com/koxudaxi/heki/blob/main/LICENSE).
