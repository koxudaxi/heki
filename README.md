# heki

<p align="center">
  <img src="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/heki-banner.png" alt="The heki banner, a snake in front of a brick wall" width="480">
</p>

heki (壁, Japanese for "wall") is a static checker for Python, written in Rust. It checks the
rules a project sets for its own code, such as which functions may commit a database transaction
or which modules a package may import. It follows calls across files and never runs your code.

`heki init --contracts high` enables `inline-suppressions = "report"` and up to three coarse
`effect-boundaries` contracts the code already follows in `heki.toml` for you to review (use
`heki recommend` or `--contracts all` for fine-grained ownership rules such as an attribute that
only one module changes). Run
`heki check` in CI and as a coding agent's last step, and a change that breaks a contract fails it,
with the contract's message as the fix. Once `heki.toml` denies suppression comments, a new
`# noqa` or `# type: ignore` fails it too.

[Agent evaluation](https://heki.koxudaxi.dev/agent-evaluation/) compares coding agents given a
project's rules as prose in `AGENTS.md` and as heki contracts.

With no configuration, heki also finds bugs that cross files, such as a cached result that its
caller in another file changes in place, or an `async` function that reaches a blocking call
through a helper.

📚 [Documentation](https://heki.koxudaxi.dev/) · 🚀 [Getting started](https://heki.koxudaxi.dev/getting-started/) · 📏 [Rules](https://heki.koxudaxi.dev/rules/) · 📜 [Contracts](https://heki.koxudaxi.dev/contracts/) · 🤖 [Coding agents](https://heki.koxudaxi.dev/coding-agents/)

[![PyPI](https://img.shields.io/pypi/v/heki)](https://pypi.org/project/heki/) [![Python versions](https://img.shields.io/pypi/pyversions/heki)](https://pypi.org/project/heki/) [![CI](https://github.com/koxudaxi/heki/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/koxudaxi/heki/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://github.com/koxudaxi/heki/blob/main/LICENSE) [![heki](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/badge/v1.json)](https://github.com/koxudaxi/heki)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/layers-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/layers-light.svg">
    <img src="https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/layers-light.svg" alt="Three nested frames: heki (the whole project: cross-file effects, state ownership, and project walls) around type checkers (types and signatures) around Ruff (single file)" width="720">
  </picture>
</p>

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

`heki recommend` (experimental) lists the contracts the code keeps today, with the evidence for
each. `heki init --contracts high` sets `inline-suppressions = "report"` and enables up to three
high-confidence coarse `effect-boundaries` contracts in `heki.toml`; fine-grained ownership
candidates stay in `heki recommend` (or `--contracts all`).

A coding agent runs `heki check` once before it ends its turn, through a
[Stop hook](https://heki.koxudaxi.dev/coding-agents/#a-stop-hook-for-claude-code) or the lines
`heki init --agents-md` writes into `AGENTS.md`, and reads the report's help as the fix to make.
Give `heki.toml` an owner in `CODEOWNERS`, so that a maintainer reviews every change to a wall.
A [`[lint.inline-suppressions]`](https://heki.koxudaxi.dev/configuration/#denying-inline-suppressions)
table with `deny = "all"` makes every suppression comment a report that fails the run, a linter's
`# noqa` and a type checker's `# type: ignore` included.

## Quick start

Run both steps in the root of a project. heki is one binary with no Python dependencies, so `uvx` runs
it with no install, and it checks a 100,000-line project in a few seconds. Later runs reuse the
[cache](https://heki.koxudaxi.dev/configuration/#the-cache) and analyze again only the changed files
and the files they reach.

1. `uvx heki check` finds bugs that cross files, with no configuration. Its default rules report only [what heki establishes](https://heki.koxudaxi.dev/precision/#certifications) under its static Python model. Every report they gave on 378 packages and a holdout of 100 more was checked by hand, and none was false. So a report can fail CI, a commit, or a coding agent's turn.
2. `uvx heki init --contracts high` writes `heki.toml` with `inline-suppressions = "report"` and up to three coarse `effect-boundaries` [walls](#walls-from-the-code) the code already keeps, plus a Ratchet baseline of today's reports, so that only new ones fail. Look over `heki.toml` before you commit it. Each wall is a decision once you keep it. Run `heki recommend` for fine-grained ownership candidates (or `--contracts all` to opt into all four kinds).

A first run on mature code often reports nothing. `heki recommend` (experimental) then lists the rules, types, and contracts that fit the project, with the evidence for each. [Getting started](https://heki.koxudaxi.dev/getting-started/) reads a diagnostic and applies a fix, and `heki check --fix` rewrites code only when it proves that the results, the calls into other code, and the changes to shared objects stay the same ([Fixes](https://heki.koxudaxi.dev/fixes/)).

## In CI, pre-commit, and coding agents

Install heki with `uv tool install heki`, `pipx install heki`, or `pip install heki`. It has no
Python dependencies, and the prebuilt wheels for Linux, macOS, and Windows need no Rust toolchain
([Installation](https://heki.koxudaxi.dev/installation/)). A run over unchanged files prints its
[cached result](https://heki.koxudaxi.dev/configuration/#the-cache).
heki is pre-release, so pin the version in CI with `uvx heki==0.35.0 check` and in the pre-commit hook.

```yaml
# .pre-commit-config.yaml
repos:
  - repo: https://github.com/koxudaxi/heki-pre-commit
    rev: v0.35.0
    hooks:
      - id: heki
```

- The [pre-commit hook](https://heki.koxudaxi.dev/adoption/#pre-commit) fails a commit on the reports in the staged files and on those whose call chain reaches them, so a project can run it without a baseline.
- In [CI](https://heki.koxudaxi.dev/adoption/#continuous-integration), a run fails on an exact error and on a report of a contract, and a Ratchet baseline lets only new reports fail.
- For a coding agent, `heki init` writes the heki section of `AGENTS.md` and installs the [Agent Skill](https://heki.koxudaxi.dev/coding-agents/#agent-skill-experimental) (experimental) if you ask, and [Coding agents](https://heki.koxudaxi.dev/coding-agents/#the-whole-setup-end-to-end) shows the whole setup.
- Editors show the reports through heki's [language server](https://heki.koxudaxi.dev/lsp/), and agents read them as JSON (`--output-format json`).

heki is pre-1.0 and can change in any release. The release notes say how to upgrade, and `heki baseline upgrade` moves a Ratchet baseline to the new release. [Adopting heki](https://heki.koxudaxi.dev/adoption/) covers baselines and CI.

## Bugs that cross files

With no configuration, `heki check` runs the default rules, which report only
[what heki proves](https://heki.koxudaxi.dev/precision/#certifications). The [Rules](https://heki.koxudaxi.dev/rules/)
page lists them all.

### Example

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

![heki check in a terminal reports MUT114, with no configuration, for a dict that an lru_cache function returned and another file changes in place](https://raw.githubusercontent.com/koxudaxi/heki/main/docs/assets/example-check.svg)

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

## Where heki fits

### With heki.toml

Each of these takes a contract, which `heki init` can propose from the code.

| If you know | It gives you | heki adds, with `heki.toml` |
| --- | --- | --- |
| tach, import-linter | which module may import which | writes, calls, and I/O that cross a layer even through allowed imports (a contract) |
| Code review, `AGENTS.md` | rules people and agents have to remember | the same rules, checked on every run (contracts) |
| Ownership (Rust) | one owner decides who may change a value | who may change, read, or call what (a contract) |
| Haskell IO, Effect-TS | the type marks the functions that do I/O | any scope you mark pure, checked for I/O through helpers without rewriting your code (a contract) |

### With no configuration

| If you know | It gives you | heki adds, with no configuration |
| --- | --- | --- |
| Ruff | style and syntax, one file at a time | what a call does across files |
| mypy, Pyright, Pyrefly, ty | declared types | parameters typed read-only changed through helpers |
| Tests, profilers, monitoring | problems on the paths that ran | `async def` reaching blocking calls, queries and new clients in loops, and locks taken again while held, before the code runs |
| Borrowing (Rust) | a shared borrow cannot change the value | a shared cached result changed in place by its caller |

## Documentation

The documentation is at [heki.koxudaxi.dev](https://heki.koxudaxi.dev/), with an index for language models at [llms.txt](https://heki.koxudaxi.dev/llms.txt).

- [Getting started](https://heki.koxudaxi.dev/getting-started/) runs heki on a project, sets it up with `heki init`, and reads a diagnostic.
- [Contracts](https://heki.koxudaxi.dev/contracts/) describes each kind of contract on one example project.
- [Coding agents](https://heki.koxudaxi.dev/coding-agents/) sets up the Stop hook, the `AGENTS.md` section, and the Agent Skill.
- [Agent evaluation](https://heki.koxudaxi.dev/agent-evaluation/) gives the method and the numbers of the evaluation above.
- [Adopting heki](https://heki.koxudaxi.dev/adoption/) covers baselines, pre-commit, and CI.
- [Rules](https://heki.koxudaxi.dev/rules/) lists every rule, and [Rule precision](https://heki.koxudaxi.dev/precision/) says when a report is exact and how the default rules were checked.
- [Configuration](https://heki.koxudaxi.dev/configuration/) and the [CLI reference](https://heki.koxudaxi.dev/cli-reference/) list every key and option.
- [Design philosophy](https://heki.koxudaxi.dev/philosophy/) says why heki works the way it does and where its name comes from.

The [Changelog](https://github.com/koxudaxi/heki/blob/main/CHANGELOG.md) lists every release. heki is licensed under the [MIT license](https://github.com/koxudaxi/heki/blob/main/LICENSE).
