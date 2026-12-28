# Configuration

heki reads `[tool.heki]` from `pyproject.toml`, or a `heki.toml` / `.heki.toml` file with the same
keys without the `tool.heki` prefix. Keys are kebab-case, as in Ruff.

```toml
[tool.heki]
target-version = "py312"            # default: inferred from project.requires-python
extend-exclude = ["generated"]      # added to the default excludes
baseline = "heki-baseline.toml"     # Ratchet baseline (heki check, --watch, the server)

[tool.heki.lint]
select = ["MUT", "EFF", "DATA", "OPT"]
extend-select = ["EFF105"]
ignore = ["OPT110"]
per-file-ignores = { "tests/**" = ["EFF"], "scripts/*.py" = ["OPT"] }
relax-async-in-tests = true
relax-slowdown-in-tests = true
fail-on = "warning"                 # warnings fail heki check too (default: "error")

[tool.heki.lint.severity]
OPT103 = "warning"
```

## Editor completion and defaults

[config-1](schemas/config-1.json) is the JSON Schema of `heki.toml`: every key with its type, the
words it takes, and its default, also for the keys of the `<contract>-defaults` tables and of
`[lint]`. For completion and checking of `heki.toml` in Taplo or Even Better TOML, put this on the
first line of the file:

```toml
#:schema https://heki.koxudaxi.dev/schemas/config-1.json
```

`heki check --output-format-json-schema config-1` prints the schema of the heki you run. A key
without a `default` has no schema default. heki derives the value from the project
(`target-version`, `src`), applies built-in behavior when the key is omitted (`exclude` keeps the
built-in exclusions), or the key does nothing until it is set (`message`, `owner`).

## Where heki finds the configuration

1. The project root is the nearest directory at or above the first path given (the current
   directory when no path is given) that holds `heki.toml`, `.heki.toml`, or `pyproject.toml`.
   The search stops at the top of the enclosing Git working tree (the directory holding the
   repository: a `.git` directory with `HEAD`, `objects`, and `refs`, or the `.git` file of a
   worktree or a submodule; Git takes any other `.git` for no repository, and so does heki):
   a configuration above it belongs to another project. Without a configuration file, the root
   is the current directory, as Ruff and ty take it, when it holds the first path; but never a
   directory above the top of the Git working tree (then the root is that top), and outside the
   current directory and any Git working tree it is the first path's own directory (the
   directory given, or the given file's directory). The language server takes its workspace
   folder for the current directory.
2. heki reads the first of `heki.toml`, `.heki.toml`, and `pyproject.toml` in that directory. A
   `pyproject.toml` without `[tool.heki]` still marks the root: its project gets the defaults.
   When the directory holds more than one configuration, `heki check` and the language server's log
   warn about those that are not read:
   ``warning: heki reads `heki.toml` and not the `[tool.heki]` table of `pyproject.toml` beside it: nothing in that table is applied or checked. Keep one of them, or name the file with `--config` ``.
   The exit code does not change, and `--config` turns the warning off.
3. `--config <path>` names the file instead. The project root stays where step 1 finds it.

One run checks one project: its configuration applies to every file of the run, also to
directories given from another project. Files given name the project of the first one:
`heki check a/one.py b/two.py` checks `a/`'s project and names `b/two.py` in a warning when it is
not in it. Check projects with their own configurations in separate runs: `heki check a/`, then
`heki check b/`.

### Which tables hold the settings

The file's name decides, as Ruff reads `pyproject.toml` and `ruff.toml`:

- A file named `pyproject.toml` holds the settings in `[tool.heki]` (`[tool.heki.lint]`,
  `[[tool.heki.ecosystem]]`, ...). Its other tables belong to the packaging standards and other
  tools. heki reads only what it infers from them: the default target version
  (`project.requires-python`) and the detected source roots (`project.name` and the workspace
  tables, see [Workspaces and monorepos](#workspaces-and-monorepos)).
- Any other file (`heki.toml`, `.heki.toml`, or the file `--config` names, whatever its name)
  holds the same keys at its top level, without the `tool.heki` prefix (`[lint]`,
  `[[ecosystem]]`).

heki never ignores a setting of the file it reads. A `[tool.heki]` table in the project's
`pyproject.toml` is not read when the settings come from `heki.toml`, `.heki.toml`, or a `--config`
file, so nothing in it is checked (heki warns about it, unless `--config` names the file), but the rest of that `pyproject.toml` still gives the default
target version and the source roots; a `pyproject.toml` that is not valid TOML is a configuration
error (exit code 2) in that case too. These are configuration errors (exit code 2):

- an unknown key in any of heki's tables;
- a `[tool.heki]` table in a file that is not named `pyproject.toml`;
- a heki setting at the top level of a `pyproject.toml` (`[[ecosystem]]` instead of
  `[[tool.heki.ecosystem]]`);
- a value of the wrong type, or one the key does not take.

A key of a contract that takes one of a few words (`references`, `unresolved`, `reach`, and the
others) and an entry in a [removed form](contracts/migrating.md#removed-forms-and-keys) are checked
in every contract and every defaults table, also in a contract of a rule the run does not select
and in a defaults table whose key every contract sets itself.

The error shows the line, says what to write instead, and links the section of this page about
the key: the key a misspelled one looks like, the table a key belongs in, or the type a value
takes, with a line to copy. With `--output-format json`, the same error is the object
`{"error": {"message", "path", "line", "column", "help", "docs", "candidates"}}` on stdout.

```text
error: pyproject.toml:5:1: unknown key `select` in [tool.heki]
  |
5 | select = ["MUT"]
  | ^
  = help: `select` is a key of [tool.heki.lint]: move it there
  = help: for example: `select = ["EFF", "MUT101"]`
  = docs: https://heki.koxudaxi.dev/configuration/#rule-selection-toolhekilint
```

### Module names follow the source roots

Module names are the paths below a source root (`app/api.py` is `app.api` below the project
root, `src/acme/io.py` is `acme.io` below `src`). heki resolves the imports between the
project's modules by these names, and they appear in messages that name a function by its full
name and in the `target`s of [baseline](adoption.md#ratchet-baselines) entries, whose `path`s
are relative to the project root.

- The `src` setting lists the source roots: directories relative to the project root, like
  Ruff's `src` and ty's `environment.root`. A file below several of them is named below the
  deepest one, and a file below none is named below the project root. `src` does not accept
  globs yet (Ruff's does): list the directories.
- Without `src`, heki detects the source roots as ty does: `src`, the directory named after the
  project (`project.name` of the `pyproject.toml`, else the root's own name) when it holds a
  directory of the same name (`acme/acme/`), and `python` (the maturin layout), each when it is
  a directory, not a package (no `__init__.py`), and holds a `.py` or `.pyi` file below it. A
  `src/` that holds only other sources (the Rust crate of a mixed project whose Python package
  sits at the root) is no source root. A source root that is a package is imported by its own
  name (`src.helpers`).
- Without `src`, heki also detects the members of the project's uv, Hatch, and PDM workspaces
  (see [Workspaces and monorepos](#workspaces-and-monorepos)).
- Other layouts need `src`: a subdirectory application whose directories are imported as
  top-level packages (`backend/config/env.py` imported as `config.env`) takes
  `src = ["backend"]`, and a `lib/` layout (`lib/matplotlib`) takes `src = ["lib"]`.
- heki takes one file for each module name: see
  [One module name in several source roots](#one-module-name-in-several-source-roots).
- Without `src`, `heki check` says so when imports of the project name files of such a directory,
  with the key to add. The text formats write the line on stderr:

  ```text
  4800 import(s) name files below `backend`, which is no source root, so heki did not follow them: set `src = ["backend"]` in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`
  ```

  The line names several directories with the most imports first, and appears when at least 1% of
  the project's own imports name such files. When
  [`heki recommend`](recommend.md) keeps a directory out of `src`, for example because two
  directories hold a file of the same name, or its path has a character of a glob (`app[0]`), the
  line gives its reason in place of the key. A directory also stays out when an entry of a contract
  can name code of a file whose module name it changes: an entry on `backend.app.db`, on the
  `app.db` it would be, or one that starts with a wildcard (`*.db`). Set `src` by hand then, and
  compare `heki inspect --contracts` before and after. In a project that has heki settings, the line names
  only the key, which goes into their file. The line
  changes no report and no exit code. The `github` format has it as a `warning` annotation titled
  `heki`, which names no file. Setting `src` turns it off (`src = ["."]` for the project root
  alone), and the `json` and `sarif` formats, `--watch`, the language server, and a run whose paths
  leave out Python files of the project do not have it. `--touched`, `--since`, and a file given as
  a path analyze the whole project, so their output has it.
- heki does not follow an import that names a file below a detected source root by its path from
  the project root (`from src.store import load` for `src/store.py`, which heki names `store`).
  `heki check` says so under the same conditions as above, and `heki recommend` and `heki init` say
  it for any number of such imports:

  ```text
  12 import(s) name files below `src` by their path from the project root (`src.store.db`), and heki does not follow them. With `src = ["."]` in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`, it does, and names every module by that path: `store.db` is then `src.store.db`, also in contracts and baselines
  ```

  No command proposes the key. With it, heki does not follow an import that names such a file
  without the directory (`import store.db`). Where the project has some, the line ends with their
  number: `It then no longer follows the 2 import(s) that name files from their source root`.
  Change the names in contracts and in the baseline with the key.

#### A project root that is a package

A directory with both a configuration file and an `__init__.py` (`scripts/heki.toml` beside
`scripts/__init__.py`) is a project root and a package. Its modules are named below it, as in any
other root: `scripts/a.py` is `a` in messages, contracts, and baselines. The code in it may import
them in each way Python allows, and the import rules (`IMP101`, `IMP201` and the others) see the
module each one loads:

| Import in `scripts/b.py` | Module | Calls through it |
| --- | --- | --- |
| `from .a import f`, `from . import a` | `a`, relative to the package | followed |
| `from a import f` | `a`, as a script run from the directory imports it | followed |
| `from scripts.a import f`, `from scripts import a`, `import scripts.a` | `a`, by the name of the directory | not followed |

A rule about calls, such as `EFF101`, says nothing about a call through the last form. Check the
directory above (`heki check .` beside a configuration there) for these, or import relatively. A store
through it counts: after `scripts.a.f = g`, a call of `f` that heki follows is no exact report.

When the directory above is a package too (`app/scripts/` beside `app/__init__.py`), the name is
`app.scripts.a`. These imports name something else: one that goes on with no module of the
directory (a library of the same name), one that takes a name `scripts/__init__.py` binds, one by
a name of the standard library, and one by a name a module or directory inside the root has too.
heki reads the name from the directory as it is checked out: in a repository whose top directory
is the package, a clone under another name leaves such imports unresolved, as Python does. A
module named in a string (`importlib.import_module("scripts.a")`) is not looked up by this name.

#### One module name in several source roots

With `src = ["a", "b"]`, `a/work.py` and `b/work.py` are both the module `work`. heki takes one of
them for every import of `work`, whichever file imports it: a package before a module file, then the
path that sorts last. Python takes the one its import path finds first. So reports on these files,
and on code that imports them, can be wrong or missing. `heki check` warns about it in every format
(the `json` format has the warning on stderr), and the language server in its log. With `--since`, the
warning is about the files as they are now, not about those of the base.

Check one source root at a time: name it in `src`, and leave the others out with `extend-exclude`.

```toml
# heki-a.toml, for `heki check --config heki-a.toml`
src = ["a"]
extend-exclude = ["./b"]
```

The file takes the place of the project's configuration, so the contracts and the lint settings go
into it too. A directory that `a` imports from stays in the run, and in `src` when it is a source root.

### Workspaces and monorepos

In a workspace, each member is a package of its own, installed from its own directory. Without
`src`, heki reads the workspace tables of the root's `pyproject.toml` and names each member's
modules the way installing the member names them, so a call from one member into another
resolves without configuration:

- the members: uv's `[tool.uv.workspace]` (`members` and `exclude`), the `workspace.members`
  and `workspace.exclude` of every Hatch environment (`[tool.hatch.envs.<env>]`, or
  `[envs.<env>]` in a `hatch.toml` next to it; a member may be a `{path = ...}` table), and
  PDM's `[tool.pdm.workspace]` (`members`). Members are directories relative to the project root
  or globs (`packages/*`; `**` spans directories), and a member must hold a `pyproject.toml`. An
  `exclude` glob drops the members of its own table it matches, and its `*` spans directories
  as uv matches it.
- a member's source roots are the ones detected for the project root, below the member:
  `packages/core/src`, the directory named after the member (`packages/core/core` when it holds
  `core/`), and `python`.
- a member without one (a flat layout) has its packages named below it: `packages/api/acme_api/`
  is the package `acme_api`. Its other files keep their names below the project root
  (`packages/api/main.py` is `packages.api.main`): several members often hold a `main.py` or a
  `scripts/` package, and these would otherwise share a name. A package that several members
  hold is named below the project root for the same reason.

For example, this uv workspace:

```text
pyproject.toml                  # [tool.uv.workspace] members = ["packages/*"]
packages/core/pyproject.toml
packages/core/src/acme_core/io.py
packages/api/pyproject.toml
packages/api/acme_api/server.py # from acme_core.io import wait
packages/api/main.py
```

has the source root `packages/core/src` and the member package `packages/api/acme_api`:
`acme_core.io` is `packages/core/src/acme_core/io.py`, so `heki check` run at the root follows
`server.py`'s call to `wait` into the other member. `heki check --generate-prompt` lists both.

The `src` setting replaces the detection, members included: `src = ["packages/core/src",
"packages/api"]` lists the same roots by hand, with `packages/api` naming all of the member's
files below it. Run heki at the workspace root: run inside a member, the member's own
`pyproject.toml` makes the member the project root, and the other members are outside it.

Without a configuration file the project root is where heki runs (see above): in a repository
without one, `heki check` run in `services/api/` names `services/api/app.py` `app`, and its
`from helpers import slow` finds `services/api/helpers.py`; run from the top of the repository,
the same file is `services.api.app` and the import is not resolved. Put a `pyproject.toml` or a
`heki.toml` in the project's directory to fix the root wherever heki runs.

## Top-level settings

| Key | Default | Meaning |
| --- | ------- | ------- |
| `target-version` | the oldest version `project.requires-python` admits, else `py312` | Python version of the code: `py311` … `py315` (or `3.11` … `3.15`). `--target-version` overrides it. See [below](#the-default-target-version) for the inference and [Scope](scope.md#the-target-python-version) for what the version changes. |
| `required-version` | none | A [PEP 440](https://peps.python.org/pep-0440/) version specifier made of operators and plain releases (`">=0.2.6"`; no pre-, post-, or dev-release suffix) the running heki must satisfy; an older or newer one stops with an error. See [Requiring a heki version](#requiring-a-heki-version). |
| `exclude` | the Ruff defaults (`.git`, `.venv`, `build`, `dist`, `node_modules`, …), plus `[tool.ruff]` `exclude` and `extend-exclude` from `pyproject.toml` when present | Replaces the excluded paths: globs, matched against the project-relative path and each of its components, and covering everything below a matched directory. Setting `exclude` stops `[tool.ruff]` exclude inheritance. |
| `extend-exclude` | `[]` | Adds excluded paths. |
| `src` | the detected source roots | Source roots, relative to the project root: the module names of the files below each are relative to it (`src = ["lib"]` names `lib/pkg/net.py` `pkg.net`). An entry that names no path under the project root gets a warning that points at it; the run goes on. See [Module names follow the source roots](#module-names-follow-the-source-roots). |
| `include` | `[]` | Further TOML files of contract tables, their defaults tables, `lambda-parameters` tables, and groups, relative to this file. See [Several configuration files](contracts/governance.md#several-configuration-files). |
| `lambda-parameters` | none | Tables giving the classes of the parameters of the lambdas passed to a parameter of a callable, by position, each with `passed-to`, `parameter`, and `classes` (`[[tool.heki.lambda-parameters]]`). Every contract reads the types. See [Types of the lambdas' parameters](contracts/effects.md#types-of-the-lambdas-parameters). |
| `groups` | none | Named lists of entries that a list uses as `@name`, each with an optional reason. See [Named groups](contracts/governance.md#named-groups). |
| `baseline` | none | Ratchet baseline file, relative to the project root, used when `--baseline` is not given: by `heki check`, `--watch`, and the language server. See [Ratchet baselines](adoption.md#ratchet-baselines). |
| `cache-dir` | `.heki_cache` | The folder of the cache of `heki check` and `heki recommend`, relative to the project root. `--cache-dir` and `HEKI_CACHE_DIR` override it. See [The cache](#the-cache). |

### The default target version

Without `target-version`, heki reads `requires-python` from the `pyproject.toml` that holds the
configuration, or, for `heki.toml` or a `--config` file that is not a `pyproject.toml`, from the
`pyproject.toml` at the project root. The same applies to the project name, the declared
dependencies, and the workspace tables: where the configuration file sits does not change them.
It takes the oldest supported version that every clause admits:

| `requires-python` | Target |
| ----------------- | ------ |
| `>=3.11` | `py311` |
| `>=3.11, !=3.11.*` | `py312` |
| `>=3.9, <3.11` (only older versions) | `py311` |
| `>=3.16` (only newer versions) | `py315` |
| `<4` (no lower bound, admits 3.12) | `py312` |
| missing, or not a version specifier | `py312` |

### Requiring a heki version

`required-version` makes a heki that does not satisfy the specifier refuse to run, as Ruff's
`required-version` does. heki checks it before any other key, so a configuration that uses keys
a newer release adds fails with this message on an older heki:

```toml
[tool.heki]
required-version = ">=0.2.6"
```

```text
error: pyproject.toml:2:20: this is heki 0.2.4, but the configuration requires `>=0.2.6`
```

An older heki cannot know which release adds a key it has never heard of. Without
`required-version` (and any heki before the release that added it rejects the key as unknown, like any
other), an unknown key is an error that says only what the table accepts. When the key is not close to a
key of its table (a close one is a typo, and the error offers it), the error also says that the
key may belong to a newer heki, names the running version, and points to `required-version` and
the changelog. It cannot say which release adds the key. `heki version --changelog` prints what
the installed release changed, and the changelog on GitHub lists every release.

### Which files are checked

- Without paths, `heki check` checks every `.py` and `.pyi` file under the current directory.
- Discovery skips hidden files and directories, the paths `exclude` and `extend-exclude` match,
  and the entries of `.gitignore` (inside a Git repository), `.ignore`, and `.hekiignore` files.
  When `exclude` is not explicitly set in `[tool.heki]` or `heki.toml`, heki also inherits
  `[tool.ruff]` `exclude` and `extend-exclude` from the project's `pyproject.toml`, so test
  fixtures and generated directories already excluded for Ruff are skipped without duplicating
  them.
  A pattern of `exclude` matches the path or any of its components (`app.py` also leaves out
  `pkg/app.py`); a leading `./` anchors it to the project root (`./app.py` leaves out the root file only), and a
  leading `/` is an absolute path (`/app.py` leaves out nothing), as in Ruff.
- Files that cannot be parsed or decoded are reported as `invalid-syntax`, an `error` in test
  code too: a test file with a syntax error runs no test. In text output (`full` and `concise`),
  when more than five files fail to parse or decode, heki collapses them into a single summary
  line on stderr, which says so when they fail the run, so real findings stay visible; pass
  `--show-parse-errors` to list every parse error individually. Machine formats (`json`, `sarif`,
  `github`) always include every `invalid-syntax` report.
- A project that keeps such files on purpose, the fixtures of a parser for example, has three ways
  to say so: leave them out with `extend-exclude`, make every such report a warning with
  `severity = { invalid-syntax = "warning" }` in [`[tool.heki.lint]`](#rule-selection-toolhekilint),
  or record them in a [baseline](adoption.md#ratchet-baselines), which still reports a file that
  breaks later.
- Ignore files apply from the top of the Git working tree that holds the project root down, as
  Git reads them: `.gitignore`, `.git/info/exclude`, and the global excludes file
  (`core.excludesFile`) only inside a working tree, and a nested working tree with its own.
  Outside a working tree, `.ignore` and `.hekiignore` files apply from the project root down,
  and a working tree below the root brings its own Git files.
  Ignore files in the directories above never hide files. When the directory given, or one on the way to it, is itself left out
  by the ignore files or hidden, they apply from that directory down.
- No contract is checked in a file that `exclude` or an ignore file leaves out, a file Git tracks
  too. In a project that declares contracts, a run says which of these files the analyzed files
  import, and what brings one back:
  ``note: the analyzed files import 1 project file(s) that are left out, so no contract is checked in them: `cogs.config` (cogs/config.py, by an ignore file); add `!cogs/config.py` to `.hekiignore` to check one, or leave it if no contract is about it``.
  Imports under `if TYPE_CHECKING:` do not count. The run does not fail for them unless
  [`unchecked-contracts`](#rule-selection-toolhekilint) is `"error"`. An `import-boundaries`
  contract still judges the import of such a file.
- Directories given are analyzed as given: heki takes the files it finds there as the whole
  program, so a chosen set such as `src` without `tests` keeps the claims of the tests out.
- A file given is checked in its project. Whether a report in it holds depends on its callers,
  subclasses, and rebindings anywhere in the project, so `heki check app/api.py` analyzes the
  project root heki finds for the file (as above, from wherever heki runs), shows and fails on
  the reports that touch the file, and fixes only the file, as
  [`--touched`](cli-reference.md#heki-check) does: `heki check <root> --touched app/api.py`.
  Several files make one run over the project of the first. With directories, every path given
  is analyzed and every report of them shown: `heki check src tests/conftest.py` checks `src`
  and the file as one program. A file the project leaves out (excluded, ignored, or not a `.py`
  or `.pyi` file) is named in a warning. `--update-baseline` and `--watch` take directories.
- A file outside any project, with no configuration file and no Git working tree above it, is
  analyzed alone, whatever its extension.
- A directory below the project root, given or the current directory, is analyzed as given. When
  its files import project modules it leaves out, the run misses what they do, and says so in a
  note naming them, and the packages above them that Python loads first (`app/__init__.py`
  for an import of `app.api.helper`).

### The cache

`heki check` keeps what its analysis found in a cache folder, as Ruff does: `.heki_cache` in the
project root, or the folder `cache-dir`, `--cache-dir`, or `HEKI_CACHE_DIR` names (the command
line first, then the environment variable, then the setting). A run whose files, configuration,
rule selection, PATHS, working directory, baseline file, Python environment of library types, and
heki build are those of a stored result, and whose environment still holds the declarations the
stored result read (below), prints that result without analyzing the project again, byte for byte
what the analysis prints. `--touched`, `--fail-on`, `--output-format`, and `--color` act on the
stored result, so they share it. A change to any analyzed file, the configuration, the baseline,
or heki analyzes the project again and replaces the result. A run reads the files and the configuration and looks the result
up before it parses any Python file, so an unchanged run costs about the time of reading the
files. heki compares what the files hold, not their modification times: an edit that keeps a
file's size and time is analyzed. In a run over part of the project, the note naming the
imported modules the paths leave out is made from the files on disk at each run.

The cache also keeps the analysis of each file. A run whose files changed since a run of the same
settings restores that analysis and analyzes again only the changed, added, and removed files and
the files whose facts they reach, as the language server does after an edit, and prints what the
analysis of the whole project prints. A run analyzes the whole project instead when the kept
analysis is missing or damaged, when the change reaches more than a quarter of the files, when the
module layout moved, when the searches of
[`unused-allowances`](contracts/governance.md#unused-allowances) may not all fit their budget (in a
run over the whole project), and with `--fix` or `--diff`.

`heki check --since REF` also keeps what it found in the base, as one more result. A run against a
base with the same files and settings takes it from there. Another base starts from the analysis of
the project, with the files that differ analyzed again, and its result replaces the one before. heki
analyzes the whole base when its contracts are others than those of the project, and where a run
after an edit would analyze the whole project. A base with a file that is a symbolic link now is
analyzed in every run.

- `heki check -n` (`--no-cache`, or `HEKI_NO_CACHE=true`) reads and writes no cache.
- `heki clean` removes the cache folder a run in the current directory uses (`--cache-dir`,
  `HEKI_CACHE_DIR`, `cache-dir` of the configuration or `--config`, else `.heki_cache` in the
  project root), and only when heki made it. It deletes the results heki wrote there, then the
  folder when nothing else is in it; any other file stays and is named. A folder without heki's
  `CACHEDIR.TAG` is left as it is, and no folder is found by its name.
- A folder heki makes holds a `.gitignore` that ignores its contents and a `CACHEDIR.TAG` for
  backup tools that names heki; a folder that already exists gets neither, so `heki clean`
  leaves it. Each result is written to a file aside and then renamed into place, so runs at the
  same time never read half a result; a damaged result, or one of another heki version, is
  ignored and written again. Each version folder keeps the results of its 8 most recently used
  runs, at most 512 MiB together.
- In CI, keep the folder between runs to reuse it, or leave it out: a run without it analyzes
  the project, as with `--no-cache`.
- `--report-suppressed` analyzes the project each time, and `--watch` keeps its own index.
  `--fix` and `--diff` take a stored result that holds no fix they would apply;
  otherwise they analyze the project to make the fixes. `--diff` writes no result. `--fix`
  stores the result of the files on disk, also after it fixed them.

`heki recommend` keeps the report it prints in the same folder, and takes `-n` and `--cache-dir`
as `heki check` does. A run whose files, configuration, rule selection, PATHS, options, working
directory, and heki build are those of a stored report, with the same baseline, the same
type checker configuration, the same saved summary snapshot, and the same Python files left out
of PATHS, prints that report byte for byte without analyzing the project. It looks the report up as
`heki check` does, before it parses the analyzed files. Each command reads only its own results.

## Rule selection: `[tool.heki.lint]`

| Key | Default | Meaning |
| --- | ------- | ------- |
| `select` | the default rules, and the contract rules | Rules to enable instead of the defaults. An empty list enables no rule before `extend-select`, as in Ruff. The rules of the contracts the configuration declares run whatever it lists, so `[]` runs the contracts alone. |
| `extend-select` | `[]` | Rules to add. |
| `ignore` | `[]` | Rules to disable. It is the switch for contracts too: a run warns about each declared contract whose rule it lists (`unchecked-contracts`). |
| `per-file-ignores` | `{}` | Glob → rules disabled in matching files (project-relative POSIX paths). As in Ruff, `*` also matches `/`: `scripts/*.py` covers `scripts/tools/worker.py` too, and a glob starting with `!` matches every file the rest of it does not: `"!src/**" = ["EFF"]` turns `EFF` off everywhere but below `src/`. |
| `severity` | `"warning"` for the rules that report slower code (`EFF102`, `EFF103`, `EFF105`, `DATA101`, and the `OPT` rules) and for `MUT110`, which reports a bug that is rarely harmful; `"error"` for the others, which report bugs that can be critical (`EFF101`: a blocked event loop holds up every other task). In test code, found as `relax-async-in-tests` finds it, `"warning"` for every default rule. The opt-in rules, the contract rules, and `invalid-syntax`, the report of a file that does not parse or decode, an `"error"`, keep their severity there | Rule → `"error"` or `"warning"`, the severity of every report of the rule, exact or heuristic, in every output, in test code too. `invalid-syntax` is accepted as a name. Without it, a heuristic report is a `warning` whatever the rule's default, unless `lint.fail` or a contract with `fail = true` makes it fail, which makes it an `error` even when this key says `"warning"`. An `error` makes `heki check` fail, so `"error"` on a rule makes its heuristic reports fail the run too. `fail-on = "warning"` makes warnings fail it. |
| `relax-async-in-tests` | `true` | Skip `EFF101`, `EFF105`, and `EFF106` in test code as pytest finds it: the functions of `test_*.py` and `*_test.py` files, `conftest.py` files, files under `test/` or `tests/`, `tests.py` files (Django's test runner), and the files the `python_files` setting of the project's pytest settings names, below its `testpaths` when one of them finds something. |
| `relax-slowdown-in-tests` | `true` | Skip the rules that report slower code (`EFF102`, `EFF103`, `EFF105`, `DATA101`, and the `OPT` rules) in test code, found as `relax-async-in-tests` finds it. A rule that reports a bug is not affected. `false` reports slower code in tests too. |
| `heuristic` | `false` | Whether the rules whose code or name is not selected also show their heuristic reports (an `EFF101` report of a blocking call that only some paths make). It runs no other rule. `--heuristic` and `--no-heuristic` override it. |
| `fail-on` | `"error"` | The least severity whose reports make `heki check` (and `--watch`) exit with code 1: `"error"`, or `"warning"` to fail on warnings too. A report of a default rule in test code and a heuristic report are warnings unless `lint.severity` sets the rule's severity, or the configuration makes them fail (`lint.fail`, or a contract with `fail = true`), in which case they are an `error`. A heuristic report can be wrong about the code, so otherwise it does not fail the run at `"error"`. Warnings are reported either way, and the language server shows them. `--fail-on` overrides it. A report of a contract with [`fail = true`](contracts/index.md#failing-on-a-contract) fails the run at either value. |
| `fail` | `[]` | Rules whose reports fail `heki check` (and `--watch`) with exit code 1 whatever their tier, named as `select` names them (`["IMP101", "EFF"]`), in test code too. `invalid-syntax` is accepted as a name; `ALL` names the rules only. A rule that is not selected reports nothing, so nothing fails on it. Like [`fail = true`](contracts/index.md#failing-on-a-contract) on a contract, it makes the severity of those reports `error` (a heuristic one shows `[error, heuristic]`) and leaves `fail-on` and the tiers as they are, and a report a [baseline](adoption.md#ratchet-baselines) records or an inline [suppression](#inline-suppressions) hides does not fail the run. An unknown rule is a configuration error. |
| `unfixable` | `[]` | Rules whose fixes `heki check --fix`, `--diff`, and `--unsafe-fixes` do not apply, named as `ignore` names them (a prefix covers every rule it matches). Their reports are still shown, and the language server still offers their fixes as code actions. Selecting a [size-dependent](fixes.md#profitability) rule (`OPT110`) and listing it here shows its reports and leaves the code as it is. An unknown rule is a configuration error. |
| `report-unused-suppressions` | `false` | Report the codes of suppression comments that suppressed no report, and the baseline entries that matched none. See [Unused suppressions](#unused-suppressions). |
| `require-suppression-codes` | `false` | Report the `# heki: ignore` comments that name no rule. See [Suppressions that name no rule](#suppressions-that-name-no-rule). |
| `inline-suppressions` | `"allow"`, with `heki check --since` `"report"` | `"report"`: every comment that suppresses heki rules is reported, so that the exceptions stay in the baseline. A table denies the suppression comments of other tools too (`# noqa`, `# type: ignore`, `# pragma: no cover`), except where its `allow` tables allow them. See [Denying inline suppressions](#denying-inline-suppressions). |
| `unmatched-paths` | `"warning"` | `"warning"` or `"error"`: what `heki check` does with a path it is given to report on, in [`--touched`](cli-reference.md#heki-check) or as a file among PATHS, that names no analyzed file: a missing file, a directory, a file that is not Python, one outside the directories given, or an excluded one. A directory among PATHS with no analyzed file below it (no Python file, or every one excluded) counts too, so a mistyped `extend-exclude` cannot turn a CI check into a run over nothing. A warning names the paths and the run goes on, and passes when nothing it shows fails it. An error stops the run with exit code 2 before it reports, prints a diff or a prompt, or rewrites a file, so that a CI job given a wrong path fails. A TOML file that is no configuration file is passed over either way, as the pre-commit hook passes every staged one. `--unmatched-paths` overrides it. |
| `unmatched-contract-entries` | in a run over the whole project, an error for an entry of `targets`, `scopes`, `importers`, or `producers`, else a warning | `"warning"`, `"error"`, or `"ignore"`: what `heki check` does with a contract entry that matches nothing in the analyzed files, and with a `scopes` entry of an [inline-suppression `allow` table](#denying-inline-suppressions) that does, which the default makes a warning. An error fails the run. See [Entries that match nothing](contracts/governance.md#entries-that-match-nothing). |
| `unchecked-contracts` | a warning | `"warning"`, `"error"`, or `"ignore"`: what `heki check` does with a declared contract it does not check. That is a contract with a rule that `ignore` or `--ignore` lists, an owner contract that judged no access and passed over some of the same names on objects of unknown type, the importers an `import-boundaries` contract could not judge before its walks reached their budget, and the [files left out](#which-files-are-checked) that the analyzed files import, which are a note unless the key is set. An error fails the run. See [Contracts a run does not check](contracts/governance.md#contracts-a-run-does-not-check). |
| `set-order-output-warnings` | `false` | `true`: [`EFF112`](rules/set-order-output.md) also counts the text of `warnings.warn` as an output, as it counts the message of a raised exception: a warning built from a set's order is reported where it is written. |
| `baseline-exact` | `false` | `true`: a [baseline](adoption.md#ratchet-baselines) entry that can shrink fails `heki check` with exit code 1, as one that matched no report does with `report-unused-suppressions`: a smaller count, fewer exact sites, a group of fewer modules. See [Exact baselines](adoption.md#exact-baselines). |
| `baseline-reasons` | `"optional"` | `"required"`: a [baseline](adoption.md#ratchet-baselines) entry in no group fails `heki check` with exit code 1. Groups of version 4 baselines give entries a reason. See [Reasons for entries](adoption.md#reasons-for-entries). |
| `exceptions` | none | A table with `entries`: the functions [`EFF121`](rules/input-error-escapes-entry.md) takes as entry points besides the `[project.scripts]` the project declares and its `__main__` blocks, by their dotted names, as contracts name them (`entries = ["pkg.api.generate", "pkg.cli.App.run"]`). A name with a colon is a configuration error that names its dotted spelling. |

- A rule is named by its code (`EFF101`), its name (`async-blocking-call`), a code prefix
  (`EFF`, `MUT2`), or `ALL`. An unknown rule is a configuration error. Its help offers the nearest
  rule, or, for a code heki no longer has, says what became of the rule. `heki rule --removed`
  lists those codes with their old names and the rule that has their reports now, and its
  `--output-format json` lets a script map old selections and suppression comments.
- Every rule is exact or heuristic ([Rule Precision](precision.md)), and its activation is
  `default`, `opt-in`, or `contract` (`heki rule --all` lists it). The default rules are exact.
  A heuristic rule is opt-in or a contract rule.
- What runs, and which reports show, depends on how the rule is selected:

  | Written | Runs | Shows |
  | --- | --- | --- |
  | nothing | the default rules | their exact reports |
  | `ALL`, or a prefix (`OPT`, `EFF1`) | every rule it matches that is not experimental | their exact reports; `heuristic = true` adds the others |
  | a code or a name | that rule, an experimental one too | every report |

  The contract rules also run without a selection, and for `ALL` or a prefix that matches them.
  They report only for a declared contract, and show every report.
- An experimental rule's behavior may still change
  ([Experimental Features](experimental.md)), so only its code or name selects it. `heki check`
  warns about a prefix that matches no other rule (`IMP3`). The `experimental` field in
  `heki rule --output-format json` says why a rule is experimental.
- A report that did not establish every premise of its claim (an `EFF101` report of a blocking
  call that only some paths make) is heuristic.
- A run of `full` or `concise` output that leaves heuristic reports out says how many in its last
  lines. With a baseline it counts those the baseline does not allow, and with
  [`--since`](adoption.md#continuous-integration) only the new ones. The line only
  informs, and changes no exit code. Setting `heuristic`, also to `false`, or giving
  `--no-heuristic` ends it. `heki recommend --all` counts them on any project.
- The opt-in rules (`DATA102`, `DATA103`, `DATA104`, `DATA105`, `EFF105`,
  `EFF106`, `EFF107`, `EFF110`, `EFF112`, `EFF114`, `EFF115`, `EFF117`, `EFF118`, `EFF119`, `EFF121`, `EFF124`, `EFF125`, `EFF126`, `IMP101`,
  `IMP104`, `IMP105`, `IMP106`, `IMP107`, `IMP302`, `MUT101`, `MUT103`, `MUT106`, `MUT107`, `MUT108`,
  `MUT111`, `MUT112`, `MUT113`, `MUT115`, `MUT118`, `MUT120`, `MUT121`, `OPT103`, `OPT110`, `OPT111`,
  `OPT112`, `OPT113`, `OPT120`, `OPT121`, `OPT130`) run only when they are selected. In `ignore`,
  a prefix covers every rule it matches, the experimental ones included.
- The command line wins: `--select` replaces `select`, `--extend-select` and `--ignore` add to the
  configured lists, and `--heuristic` / `--no-heuristic` replace `heuristic`.

```toml
[tool.heki.lint]
select = ["ALL"]   # every rule that is not experimental
heuristic = true   # with their heuristic reports
```

## Contracts

Contracts have their own pages, starting with [Contracts](contracts/index.md). A configuration
that writes a contract form or key heki no longer reads fails with exit code 2, and
[Migrating contracts](contracts/migrating.md) says what to write instead of each. Older
links to the sections of this page that moved there arrive at this table, which links to each
section's new place.

| Section | Page |
| ------- | ---- |
| <a id="defaults-for-the-tables-of-a-kind"></a>[Defaults for the tables of a kind](contracts/advanced.md#defaults-for-the-tables-of-a-kind) | [Advanced keys](contracts/advanced.md) |
| <a id="named-groups"></a>[Named groups](contracts/governance.md#named-groups) | [Governance and baselines](contracts/governance.md) |
| <a id="reasons-for-allowances"></a>[Reasons for allowances](contracts/governance.md#reasons-for-allowances) | [Governance and baselines](contracts/governance.md) |
| <a id="unused-allowances"></a>[Unused allowances](contracts/governance.md#unused-allowances) | [Governance and baselines](contracts/governance.md) |
| <a id="several-configuration-files"></a>[Several configuration files](contracts/governance.md#several-configuration-files) | [Governance and baselines](contracts/governance.md) |
| <a id="write-owners"></a>[`write-owners`](contracts/ownership.md#write-owners) | [Ownership contracts](contracts/ownership.md) |
| <a id="items-of-a-container-class"></a>[Items of a container class](contracts/ownership.md#items-of-a-container-class) | [Ownership contracts](contracts/ownership.md) |
| <a id="read-owners"></a>[`read-owners`](contracts/ownership.md#read-owners) | [Ownership contracts](contracts/ownership.md) |
| <a id="call-owners"></a>[`call-owners`](contracts/ownership.md#call-owners) | [Ownership contracts](contracts/ownership.md) |
| <a id="calls-of-an-attribute-on-any-receiver"></a>Calls of an attribute on any receiver (removed) | [Project checks over heki facts](contracts/project-checks.md) |
| <a id="names-of-a-modules-namespace"></a>[Names of a module's namespace](contracts/ownership.md#names-of-a-modules-namespace) | [Ownership contracts](contracts/ownership.md) |
| <a id="patch-calls"></a>[Patch calls](contracts/ownership.md#patch-calls) | [Ownership contracts](contracts/ownership.md) |
| <a id="symbols-outside-the-project"></a>[Symbols outside the project](contracts/ownership.md#symbols-outside-the-project) | [Ownership contracts](contracts/ownership.md) |
| <a id="globs-on-objects-of-unknown-class"></a>[Globs on objects of unknown class](contracts/ownership.md#globs-on-objects-of-unknown-class) | [Ownership contracts](contracts/ownership.md) |
| <a id="allowed-and-forbidden-functions"></a>[Allowed and forbidden functions](contracts/ownership.md#allowed-and-forbidden-functions) | [Ownership contracts](contracts/ownership.md) |
| <a id="effect-boundaries"></a>[`effect-boundaries`](contracts/effects.md#effect-boundaries) | [Effect boundaries](contracts/effects.md) |
| <a id="names-of-a-project-module-in-read-entries"></a>[Names of a project module in read entries](contracts/effects.md#names-of-a-project-module-in-read-entries) | [Effect boundaries](contracts/effects.md) |
| <a id="lambda-scopes"></a>[Functions and lambdas a call passes](contracts/effects.md#functions-and-lambdas-a-call-passes) | [Effect boundaries](contracts/effects.md) |
| <a id="readonly-returns"></a>[`readonly-returns`](contracts/ownership.md#readonly-returns) | [Ownership contracts](contracts/ownership.md) |
| <a id="invalidation"></a>[`invalidation`](contracts/ownership.md#invalidation) | [Ownership contracts](contracts/ownership.md) |
| <a id="import-boundaries"></a>[`import-boundaries`](contracts/imports.md#import-boundaries) | [Import contracts](contracts/imports.md) |
| <a id="walk-mirrors"></a>[`walk-mirrors`](contracts/walk-mirrors.md#walk-mirrors) | [Walk mirrors](contracts/walk-mirrors.md) |
| <a id="modules-reached-by-value"></a>[Modules reached by value](contracts/imports.md#modules-reached-by-value) | [Import contracts](contracts/imports.md) |
| <a id="relative-imports-only"></a>[Relative imports only](contracts/imports.md#relative-imports-only) | [Import contracts](contracts/imports.md) |
| <a id="path-boundaries"></a>[`path-boundaries`](contracts/effects.md#path-boundaries) | [Effect boundaries](contracts/effects.md) |
| <a id="failing-on-a-contract"></a>[Failing on a contract](contracts/index.md#failing-on-a-contract) | [Contracts](contracts/index.md) |
| <a id="keeping-a-contract-out-of-the-baseline"></a>[Keeping a contract out of the baseline](contracts/governance.md#keeping-a-contract-out-of-the-baseline) | [Governance and baselines](contracts/governance.md) |
| <a id="how-contracts-report"></a>[How contracts report](contracts/ownership.md#how-contracts-report) | [Ownership contracts](contracts/ownership.md) |
| <a id="restricting-the-allowed-writers"></a>Restricting the allowed writers (removed) | [Project checks over heki facts](contracts/project-checks.md) |
| <a id="entries-that-match-nothing"></a>[Entries that match nothing](contracts/governance.md#entries-that-match-nothing) | [Governance and baselines](contracts/governance.md) |

## Imports: `[tool.heki.imports]`

Which imports the import rules count, and which distributions provide the modules they import.

| Key | Default | Meaning |
| --- | ------- | ------- |
| `cycle-edges` | `["body"]` | The timing classes of the imports [`IMP101`](rules/import-cycle.md) follows when it looks for modules importing each other: `"body"`, `"lazy"`, `"function"`, and `"type-checking"`. |
| `module-distributions` | `{}` | The distributions that may provide a module outside the project, by the module: [`IMP302`](rules/optional-dependency-at-import-time.md) takes them for the module and the modules below it, instead of the catalog's and the distributions named like the module. |

```toml
[tool.heki.lint]
extend-select = ["IMP101"]

[tool.heki.imports]
cycle-edges = ["body", "lazy"]   # also the lazy imports the module body does not read
```

- `"body"`: an import that runs while its module loads: in the module body or a class body the
  module body runs, on any branch or inside `try`. A constant by-name import there
  (`importlib.import_module("pkg.db")`) counts, and so does a lazy import (`lazy import`, or a
  name `__lazy_modules__` lists, a relative import by the absolute name it resolves to)
  whose name the module body or a class body it runs reads, also in an annotation a decorator or
  base class reads as it defines the class or function (`@dataclass`, `NamedTuple`, `TypedDict`).
- `"lazy"`: a lazy import whose name no code that runs while its module loads reads (the module
  body, the class bodies it runs, the functions it calls); it runs at its first use.
- `"function"`: an import inside a function, which runs when the function does.
- `"type-checking"`: an import under `if TYPE_CHECKING:`, which never runs.
- An import whose class heki cannot tell (a lazy import whose reads it cannot place, such as a
  read in a function the module body calls, or one `__lazy_modules__` lists in code for a
  version before 3.15, which may run lazily or not) counts for no class.

`IMP302` compares the modules a package loads with the distributions its `pyproject.toml`
declares. A distribution provides the modules named like it (PEP 503 names:
`ruamel.yaml` and `ruamel_yaml` are both `ruamel-yaml`), and the catalog knows the common ones
named otherwise (`PyYAML` provides `yaml`, `Pillow` provides `PIL`). For any other,
`module-distributions` says it, and it also settles a module several declared distributions may
provide:

```toml
[tool.heki.imports]
module-distributions = { cv2 = ["opencv-python-headless"], "google.cloud.storage" = ["google-cloud-storage"] }
```

- Each key is a module name; it covers the module and every module below it, and the longest key
  naming a module decides it.
- Distribution names are compared as PEP 503 normalizes them. A module the map gives only
  distributions the project does not declare is not judged, and neither is one the map gives a
  distribution that is installed with the package.

`IMP302` also reads the `uv.lock` beside `pyproject.toml`, which says what the project's
dependencies install. No setting names the file, and no other rule reads it.

## Library types: `[tool.heki.library-types]`

heki types the receivers of library calls from the declarations it ships: the standard library's
and the bundled third-party stubs. This table connects the project's own Python environment: a
call into one of its packages is typed from the `.pyi` declarations the package or its stub
package holds, as a call into a bundled library is. `heki library-types show` lists the
environment and those declarations.

Without the table, heki reads no environment, whatever the shell has activated: `VIRTUAL_ENV` and
a `.venv` directory change nothing.

```toml
[tool.heki.library-types]
discover-python = true
```

| Key | Default | Meaning |
|---|---|---|
| `python` | none | The environment: a virtual environment or prefix directory (Conda, Pixi, a system install), or a Python executable inside one, relative to the project root. `--python` overrides it. |
| `discover-python` | `false` | Without `python`, find the environment (below). `--discover-python` and `--no-discover-python` override it. |

With `discover-python = true` and no `python`, heki takes the first of:

1. ty's `environment.python`: `[environment]` of `ty.toml`, else `[tool.ty.environment]` of
   `pyproject.toml`, in the project root, so that heki reads the environment the type checker
   reads.
2. `VIRTUAL_ENV`, as an activated virtual environment and `uv run` set it.
3. `CONDA_PREFIX` of an active Conda environment that is not a base one, or of a Pixi environment
   (`conda-meta/pixi`), when it holds a Python. `CONDA_DEFAULT_ENV` of `base` or `root`, or
   `_CONDA_ROOT` naming the prefix, marks a base environment.
4. `.venv` in the project root. heki does not look in the directories above it.

A base Conda environment, a `python` on `PATH`, `PYTHONPATH` and the user site directory are
never taken: they belong to the machine rather than to the project. A `VIRTUAL_ENV` that holds the
running heki and lies outside the project is heki's own tool environment (pre-commit's hook
environment, `uvx`), and discovery passes over it, unless it extends another environment
(`uv run --with heki`). When no step finds an environment, each run prints one warning that names
the steps.

`--python` and the editor's `python` option are taken only when the project reads library types:
it sets `python` or `discover-python = true`, or the run passes `--discover-python`. A path given
by `--python` or `python` that names no environment is an error (exit code 2).

heki reads the environment from its files and never runs its interpreter:

- A directory with `pyvenv.cfg` is a virtual environment. heki reads its `version` (or
  `version_info`), `include-system-site-packages`, `home` and `extends-environment`.
- Another directory is a prefix. With several Python versions under its `lib`, the one
  `conda-meta/python-*.json` names is taken.
- A file is a Python executable. Its environment is the directory above its `bin` or `Scripts`
  directory, else the directory that holds it.
- The site-packages directories are the environment's (`lib/python3.X/site-packages`, also
  `python3.Xt`, or `Lib/site-packages` in a Windows layout, then the one under `lib64` when it is
  another directory), then the extended environment's, then the base interpreter's when
  `include-system-site-packages = true`.
- Each `.pth` file of a site-packages directory adds the directories its lines name, right after
  that site-packages directory, as `site` adds them. The files are read in name order. A name
  that starts with `.` or a hidden file is skipped. A line that starts with `#` or `import ` is
  skipped as written (`import` lines run code), a line that names a directory keeps its leading
  whitespace and loses its trailing whitespace, as in `site`. A file that is not UTF-8 is
  skipped with a note, so that the result does not depend on the locale. A directory inside the
  project is the project's own code, and an editable install through an import hook
  (`__editable___*_finder.py`) is not read.

A script with inline metadata (a `# /// script` block, PEP 723) does not take the project's
`.venv`, as ty does not: the script declares its own dependencies. An environment from
`VIRTUAL_ENV`, Conda, ty's setting or `python` is the script's too.

`heki library-types show` prints the environment taken and the step that chose it, the
directories modules are found in, the `.pyi` declarations they hold (a stub package `N-stubs`
before the package itself), what was passed over, and for each file it is given whether the file
takes the environment. A declaration of a standard-library name or of a namespace heki's catalog
registers (`requests`, `sqlalchemy`, and the others of `opaque_packages`), also as a stub package,
is marked stopped: those are never read from an environment. A declaration of a namespace heki
bundles stubs for (`dateutil`) is marked as replacing the bundled stubs. A file is read as heki
reads every source, with the encoding its declaration names, and a file that cannot be read or
decoded is an error (exit code 2).

A package's declarations are read on the first lookup of a name under it, once per run: a
package the project imports but never calls into is not read. The names they take from the
standard library resolve through the standard library's declarations heki ships, and a name of
another package of the environment is not followed. A module of the project with the package's
name is what the import binds, and its own code answers. The declarations found for a name replace
the bundled stubs of that name also when they give no rows: a `.pyi` file that is empty, does not
parse or is not UTF-8 declares nothing for its module.

The cache keeps, with a result, what the run read of the environment: for each name the run looked
up, the `N-stubs`, `N` and `N.pyi` entries of each directory modules are found in, and for each
package it read, the directories it listed and the bytes of each `.pyi` file it read. A change
there analyzes the project again: a declaration file that changed, an entry added to or removed
from a directory of a package read, or a stub package, package or `.pyi` module installed or
removed under a name the run looked up. An install under a name the run never looked up does not,
and neither does a module `N.py` alone, from which heki reads no declarations. A `.pth` file that
adds a directory modules are found in changes the environment itself, and so the stored result
taken ([The cache](#the-cache)).

A report that rests on what the environment declares is heuristic: nothing pins those
declarations, and where the environment holds another release of the package, the call may run
other code. This holds for a call on a value a declaration of the environment typed, and on what is
read, called, iterated, or awaited from such a value, also through a function that returns it
or an attribute or module variable that holds it, in any file. heki records this per function: a
function whose analysis reads a declaration of the environment, or a value it typed, rests on the
environment, and so does every function calling it. No call such a function makes is established,
and every report made in it is heuristic, whatever its rule. Such a report records the premise
"Every implementation" as open with the cause `unlocked-library-type`
(`heki dump-open-premises`), does not fail a default `heki check`, and `heki check --fix` leaves
an `OPT101` or `OPT102` rewrite there to the author. A lock that pins
the environment's declarations is planned. The standard library's declarations and the bundled
stubs keep their reports exact.

## Ecosystem knowledge: `[[tool.heki.ecosystem]]`

heki ships a catalog of blocking, async-safe, and offloading APIs of the standard library and
common packages (`requests`, `httpx`, `aiohttp`, `sqlalchemy`, `django`, `redis`, `pandas`, …).
Add your own or override an entry:

```toml
[[tool.heki.ecosystem]]
symbol = "mypkg.db.run_query"
effects = ["blocking_db", "db_query"]

[[tool.heki.ecosystem]]
symbol = "mypkg.workers.in_thread"
offloads-blocking-arg = 0     # calls its first argument on a thread
async-safe = true

[[tool.heki.ecosystem]]
symbol = "mypkg.logging.emit"
excluded = true               # never reported
```

| Key | Meaning |
| --- | ------- |
| `symbol` | Fully qualified function or method name (`package.module.Class.method`). |
| `effects` | Any of `blocking_net`, `blocking_db`, `blocking_subprocess`, `blocking_sync`, `sleep`, `blocking_fs`, `unpooled_client_alloc`, `db_query`, `quadratic_realloc`, `checkpoint` (an await where a cancelled AnyIO or Trio scope raises, `EFF118`), and what an [`effect-boundaries`](contracts/effects.md#effect-boundaries) contract and `heki inspect` read: `net`, `db`, `fs`, `subprocess` (what the call uses, blocking or not), `wait` (it waits without I/O of its own), and `output` (a warning, a log record, `print`, a write to `sys.stdout` or `sys.stderr`). A blocking effect implies the one without `blocking_`. `effects = []` says the call does nothing of all this. An entry for a library function that leaves `effects` out does not say what the call does, so the token `unknown` still reports it. |
| `async-safe` | Safe to call from `async def`: it never blocks the event loop, so the blocking effects in `effects` are ignored (`db_query` and `unpooled_client_alloc` still count in loops, and `net`, `db`, `fs`, `subprocess` and `wait` for the contracts that forbid them). |
| `offloads-blocking-arg` | Index of the callable argument this function runs on another thread (the receiver is not counted). |
| `excluded` | Never reported (logging and similar). Of its effects the call keeps only `output`. |
| `copy-sanitizer` | Returns a copy of its first argument (or receiver), ending `MUT202` protection: `"deep"` copies everything below it too; `"shallow"` (or `true`) copies only the object itself, so the values below it stay protected. |
| `return-type` | The class of the objects the call returns (a factory: `mypkg.db.open` returning `sqlite3.Connection`), whose methods are then looked up in the catalog. `"Self"`: an object of the receiver's class (a builder method such as `with_options`, also on a project subclass of the library class). A value of the call can name the class ([Results named by an argument](#results-named-by-an-argument)). |
| `attribute-type` | The class of what reading the attribute `symbol` names (`package.module.Client.chat`) on an instance of a library class gives, whose members are then looked up in the catalog: `client.chat.completions.create(...)` reaches the catalog's `create`. It takes no other key. The read is typed only where nothing in the project may change it: no project subclass of the class binds the name or defines `__getattribute__`, and no base heki knows nothing of comes before the library class. |
| `sync-lock-or-tx` | A `with` over an instance of this class, or over the result of this call, holds a synchronous lock or a database transaction (`EFF106`); an instance of such a class is a thread lock for `EFF117`. |
| `non-reentrant-lock` | An instance of this class is a lock its holder cannot take again: acquiring it while the same thread or task holds it waits forever (`EFF109`). |
| `one-at-a-time` | Tasks may not be inside this method on one object at once (`EFF110`): `"always"` (a second task's call raises), `"when_unbound"` (only while the object holds no connection, as an `AsyncSession`), or `"unbinds"` (as `"when_unbound"`, and the object holds no connection after the call: `commit`). |
| `writes-in-order` | The call writes an argument to a file or a stream, or serializes it into text, in the order of its elements (`EFF112`): a mapping's keys and a sequence's items in their iteration order. `{ arg = 0, param = "data" }` names the argument (a position not counting the receiver, or a keyword; `{}`: every positional argument, as `print`), `sorted-by = "sort_keys"` the keyword argument that sorts mapping keys first, and `sorted-by-default = true` a call that sorts them unless told otherwise. |
| `task-scope` | A `with` over the result of this call, or over an instance of this class, holds a cancel scope of the task that enters it until the `with` exits: a task group, a nursery, a timeout, or a cancel scope (`asyncio.timeout`, `anyio.create_task_group`, `trio.open_nursery`). While the `with` is open, a cancellation of the scope (its deadline, a failing child task) cancels that task. |
| `wraps-generator` | The call turns the generator function passed to it into a context manager, which runs the generator to its first `yield` on entry and resumes it on exit (`fastapi.Depends`, `contextlib.contextmanager(f)` called by hand, Starlette's `lifespan=`). `{ arg = 0, param = "dependency" }` names the argument: a position not counting the receiver, or a keyword. |
| `context-token` | The call sets a context variable (a value of the current `contextvars.Context`) for the code that runs after it in the same context. `true`: a `with` over the result of this call, or over an instance of this class, sets it on entry and takes it back on exit (`opentelemetry.trace.use_span`, `Tracer.start_as_current_span`, `structlog.contextvars.bound_contextvars`, `sentry_sdk.new_scope`, `logfire.span`). `{ reset = "opentelemetry.context.detach" }`: the call sets it and returns a token, and the value stays set until the token is handed to `reset`, a function by its dotted path, or a method of the same receiver by its name (`contextvars.ContextVar.set` takes `reset = "reset"`). A generator suspended at a `yield` in between leaves the value set for the code iterating it. `false` takes a built-in entry's off. |
| `data-value` | The call returns a data value, or reading the attribute `symbol` gives one: `"json"`, a value a JSON, YAML or TOML loader builds (`None`, a `bool`, an `int`, a `float`, a `str`, and lists and `str`-keyed dicts of them). The data keeps `true` and `1` apart; Python merges them under hashing and equality (`True == 1`, `{1, True} == {1}`). The built-in catalog marks `json.load` and `json.loads`, `tomllib.load` and `tomllib.loads`, PyYAML's `yaml.safe_load`, `load`, `full_load` and `unsafe_load`, and `orjson.loads`. `false` takes a built-in entry's off. Read by the opt-in [`DATA102`](rules/merged-json-kinds.md) and [`DATA103`](rules/json-falsy-as-absent.md). |
| `data-key` | The call's result keeps a data value's kinds apart: a key or comparator function that tells `true` from `1` (one returning `(type(v).__name__, v)`). |
| `nondeterminism` | The call gives a value that changes from run to run: `"clock"`, the time of the call (`pendulum.now`), or `"random"`, a random value (`numpy.random.rand`). The [effect boundaries](contracts/effects.md#values-that-change-from-run-to-run) that forbid `nondeterminism` report it, with "reads the clock" or "draws a random value". The built-in catalog marks the standard library's clock and random functions. `false` takes a built-in entry's off. |

- An override sets the keys it lists on the built-in entry for the same symbol. The keys it leaves
  out keep their built-in values; `effects = []` removes every effect.
- An entry may name a function or method of the project, by the module that defines it (the
  built-in catalog never describes the project's own functions).

For a project function:

| Key | Effect |
| --- | ------ |
| `effects` | added to what heki finds in its body |
| `excluded` | keeps every effect of the body from its callers |
| `async-safe` | keeps the blocking effects of the body from its callers |
| `return-type` | types its result, over its annotation |
| `offloads-blocking-arg` | the parameter the body offloads, counted as for a library method |
| `data-value` | its result is a data value; on an attribute of a project class (`mypkg.schema.Schema.default`), what reading it gives |
| `data-key` | its result keeps a data value's kinds apart |
| `copy-sanitizer`, `sync-lock-or-tx`, `non-reentrant-lock`, `one-at-a-time`, `writes-in-order`, `task-scope`, `wraps-generator`, `context-token`, `nondeterminism`, `attribute-type` | not read: library symbols only (the project's own declarations type its attributes) |

### Results named by an argument

`return-type` can say that the class of the result is an argument of the call:

| Text | The result |
| --- | --- |
| `"$model()"` | an object of the class passed as the parameter `model` |
| `"$rows~0"` | the first type argument of the value passed as `rows`: a `C` of a `mypkg.db.Rows[C]` or a `list[C]` |
| `"$item"` | the value passed as `item` |
| `"~0"` | the first type argument of the receiver of a method |
| `"mypkg.db.Rows[$model()]"` | a `mypkg.db.Rows` that keeps the class as its type argument |
| `"*$rows~0"` | the same as `"$rows~0"`, or of a tuple its first item: the first column of a `mypkg.db.Rows[tuple[C, int]]` |
| `"typing.Awaitable[$model()]"` | a coroutine, and an object of the class once the code awaits it |

A parameter goes by its name or its position, the receiver not counted: `$0` is the first. For a
function of a library, heki does not know the position of a name, so `$model` reads the keyword
`model=` and `$0` the first positional argument. A function of the project takes both, and
`Repo.find(repo, Order)` passes the same `$0` as `repo.find(Order)`. The text of an `async def` of
the project says what awaiting it gives.

A session of an internal library, and a function of the project without annotations:

```toml
[[tool.heki.ecosystem]]
symbol = "mypkg.db.Session.find"            # session.find(Order, 1)
return-type = "$0()"

[[tool.heki.ecosystem]]
symbol = "mypkg.db.Session.select"          # session.select(Order)
return-type = "mypkg.db.Rows[$0()]"

[[tool.heki.ecosystem]]
symbol = "mypkg.db.Rows.first"              # session.select(Order).first()
return-type = "~0"

[[tool.heki.ecosystem]]
symbol = "shop.repository.load"             # load(1, model=Order)
return-type = "$model()"
```

Only a class of the project counts for `$model()`. Contracts read the class of such an object,
and no exact report rests on it. The object lookups of SQLAlchemy, SQLModel and Django need no
entry, and neither does a function of the project whose annotations say the same
(`def load(id: int, model: type[T]) -> T`). A type variable with constraints
(`TypeVar("T", Order, Invoice)`), or one that the class of the method binds
(`class Repo(Generic[T])`), does not name the result: the call has the declared type.

## Inline suppressions

```python
x = load()            # heki: ignore[EFF101]
y = load()            # heki: ignore[EFF101, async-blocking-call]
z = load()            # heki: ignore
w = load()            # noqa: EFF101
```

- A suppression applies to the line of the diagnostic.
- Codes and rule names are accepted.
- A `# noqa:` list ends at the first word that is not a code, `*`, or a rule name, as in Ruff, and
  the words after it are a note. `# noqa: F401 re-export` names `F401` only, and a rule named in
  the note (`# noqa: E501 see EFF101`) suppresses nothing.
- A comment without codes (`# heki: ignore`, `# noqa`) silences every rule on that line.
- What follows `# noqa` is read as in Ruff: a note without a colon leaves it without codes
  (`# noqa because the loop is idle`), and blanks may come before the colon of a list
  (`# noqa : EFF101`).
- A bracketed list that is not closed or names no rule (`# heki: ignore[`, `# heki: ignore[]`)
  silences nothing.
- To keep a rule away from whole files, use [`per-file-ignores`](#rule-selection-toolhekilint).

### Unused suppressions

```toml
[tool.heki.lint]
report-unused-suppressions = true
```

With `report-unused-suppressions = true`, `heki check`, `--watch`, and the language server report
each code of a suppression comment that suppressed no report in the run (`unused-suppression`), as
Ruff's `RUF100` and basedpyright's `reportUnnecessaryTypeIgnoreComment` do:

```console
$ heki check --output-format concise
a.py:6:12: unused-suppression [error] No `EFF101` report on this line to suppress
```

- A code is judged only when its rule ran on the file. A rule that did not run reported nothing a
  suppression could match, so its codes are never reported: an opt-in rule not selected, a
  rule `--select` leaves out or `per-file-ignores` turns off in the file, and `MUT103` without
  a summary snapshot that holds effect summaries.
- A code that names no heki rule is another tool's and stays: `F401` in `# noqa: F401, EFF101`.
  A suppression without codes is never reported as unused: a bare `# heki: ignore` covers rules
  that did not run, and a bare `# noqa` belongs to Ruff as much as to heki.
- A run judges what it reported, under its configuration: with `relax-async-in-tests`, a
  suppression of `EFF101` in a test suppresses nothing. A run over a directory of a project misses
  the reports that come from the others (`heki check app` when the blocking call is in `lib/`),
  so judge, and fix, on the whole project: to look at some files, name them or pass them to
  `--touched`, which keeps the analysis whole, as the pre-commit hook does.
- `heki check --fix` (and `--diff`) removes the unused codes, and the language server offers the
  same edit as a quick fix. The other codes stay; a suppression left without codes goes, with
  the blanks before it, and so does its line when the comment is alone on it. Other text of the
  comment stays (`# type: ignore`), and so does the note after the codes of a `# noqa:` list while
  a code stays: `# noqa: F401, EFF101 kept` becomes `# noqa: F401 kept`. The note goes with the last
  code, as the text after `# heki: ignore[EFF101]` does. Without the setting, `--fix` leaves
  suppressions as they are.
- The reports are errors, so they fail `heki check`. A suppression comment does not suppress
  them: the setting turns them off. A baseline records them as it records other reports.
- With a [baseline](adoption.md#ratchet-baselines), `heki check` also reports an entry that
  matched no report of a rule that ran on its file, when the file was checked, and exits with
  code 1: `error: baseline entry a.py::handler EFF101 `time.sleep` matched no report
  (`--update-baseline` removes it)`. A heuristic report that the run withholds still matches its
  entry. Without the setting (or [`baseline-exact`](adoption.md#exact-baselines), which reports
  them too), the entry gets a note that it can shrink.

### Suppressions that name no rule

```toml
[tool.heki.lint]
require-suppression-codes = true
```

With `require-suppression-codes = true`, a `# heki: ignore` without codes is reported
(`suppression-without-code`, an error), as basedpyright's `reportIgnoreCommentWithoutRule` does.
Its help names the rules it suppressed in the run (`# heki: ignore[EFF101]`). It still suppresses
every rule on its line: the setting reports the comment and changes nothing else. A bare `# noqa`
is not reported, since Ruff reads it too (its `PGH004` reports it).

### Denying inline suppressions

```toml
[tool.heki.lint]
inline-suppressions = "report"
```

`heki init` writes this value, or `{ deny = "all" }` when it sets up coding agents.

With `inline-suppressions = "report"`, `heki check`, `--watch`, and the language server report each
comment that suppresses heki rules on its line (`inline-suppression`, an error), for a project that
keeps its exceptions in a [baseline](adoption.md#ratchet-baselines):

```python
import time


async def poll() -> None:
    time.sleep(1)  # heki: ignore[EFF101]
    time.sleep(1)  # noqa
    print("polled")  # noqa
    print("done")  # noqa: E501
```

```console
$ heki check --output-format concise
a.py:5:20: inline-suppression [error] `# heki: ignore[EFF101]` suppresses heki rules inline
a.py:6:20: inline-suppression [error] `# noqa` suppresses heki rules inline
```

- A `# heki: ignore`, with or without codes, and a `# noqa:` list that names a heki rule by its code
  or its name are reported whatever they hide. A bare `# noqa`, which linters read too, is reported
  only where it hides a report that the run would show: not one of a rule that is not selected or
  that `per-file-ignores` turns off there, or a heuristic report the run withholds. When `deny`
  covers `noqa` (below), every bare `# noqa` is reported. A list that names only other tools' codes
  (`# noqa: E501`) is not, and the comment is read as the suppressions read it: a rule named in
  the note after the codes (`# noqa: E501 see EFF101`) suppresses nothing and is not reported.
- Each directive of a comment is a report of its own: `# heki: ignore[EFF101]  # noqa` is two where
  both hide the report.
- The comment still suppresses the reports it names: the setting reports the comment and changes
  nothing else. Its help says to fix what heki reports, or ask a maintainer to allow this comment
  in `lint.inline-suppressions`.
- A baseline records these reports as it records other reports, so a project that adopts the
  setting can record its comments and fail only on new ones. With
  [`report-unused-suppressions`](#unused-suppressions), an entry of a comment that is gone, or of a
  bare `# noqa` that hides no report now, is an error, as other entries that match nothing are.
- `"report"` is the table `deny = ["heki"]` below, and `"allow"`, the default, reports nothing.
  With `heki check --since REF`, the default is `"report"`, on the lines the change adds or modifies.
  A project that wants a new comment of any tool to fail that run sets
  `inline-suppressions = { deny = "all" }`. A comment for other tools that the code had at `REF`
  is not reported again when its line moves within the function or is reformatted, unless it then
  holds for more code ([Continuous integration](adoption.md#continuous-integration)). A change can
  loosen the setting itself: `--locked-config` reads it as `REF` has it
  ([A change that edits its own check](adoption.md#a-change-that-edits-its-own-check)).

Written as a table, the setting denies the suppression comments of other tools as well as heki's
own: a linter's `# noqa`, a type checker's `# type: ignore`, coverage's `# pragma: no cover`. A
project, or a team that lets a coding agent write code, decides where each kind of comment may
stand, and every other one fails the run:

```toml
[tool.heki.lint.inline-suppressions]
deny = "all"
message = "fix the code, or ask a maintainer to allow the comment"

[[tool.heki.lint.inline-suppressions.allow]]
scopes = ["app.legacy", "app.io.load_untyped"]
tools = ["type-checkers"]
codes = ["import-untyped"]
```

| Key | Default | Meaning |
| --- | ------- | ------- |
| `deny` | `"all"` | The tools whose comments are reported: `"all"`, or a list of the tools and groups below. Writing the table turns the wall on, so a table of only `allow` entries denies every comment it does not allow. |
| `message` | none | The help of every report, in place of the default one: what to do instead of the comment. |
| `allow` | `[]` | `[[tool.heki.lint.inline-suppressions.allow]]` tables, each allowing some comments somewhere. |

An allow table takes:

| Key | Default | Meaning |
| --- | ------- | ------- |
| `tools` | required | The tools and groups whose comments it allows. |
| `scopes` | everywhere | Where it allows them: modules, classes, and functions, written as the [`allowed-*` entries of a contract](contracts/index.md) name places (below). |
| `codes` | any codes, and none | The codes the comments may name, as each tool writes them, compared without case. A code is the same under each of its names: a heki rule by its code or its name, a pylint message by its id or its symbol, an old one included (`W0611` is `unused-import`), and a bandit test by its id or its name (`B101` is `assert_used`). A pylint name of several messages (`missing-docstring`, a category such as `W`, or a checker) is allowed when the tables allow each of them: `C0114`, `C0115`, and `C0116` allow `missing-docstring`. |

The names `deny` and `tools` take:

| Name | Kind | Comments it covers |
| --- | --- | --- |
| `heki` | tool | `# heki: ignore[...]`, and the part of a `# noqa` that suppresses heki rules |
| `noqa` | tool | `# noqa`, `# noqa: CODES` (read by Ruff and flake8) |
| `ruff` | tool | `# ruff: noqa`, `# ruff: noqa: CODES`, `# ruff: ignore[...]`, `# ruff: disable[...]`, `# ruff: file-ignore[...]` |
| `flake8` | tool | `# flake8: noqa` |
| `pylint` | tool | `# pylint: disable=`, `disable-next=`, `disable-msg=`, `skip-file`, `disable-all` |
| `bandit` | tool | `# nosec`, `# nosec B101` |
| `type-ignore` | tool | `# type: ignore`, `# type: ignore[...]` (read by mypy, pyright, ty, and pyrefly) |
| `mypy` | tool | `# mypy: ignore-errors`, `# mypy: disable-error-code=`, and the flags that relax checking |
| `pyright` | tool | `# pyright: ignore[...]`, `# pyright: basic` and `standard`, a rule set below `error` |
| `ty` | tool | `# ty: ignore[...]` |
| `pyrefly` | tool | `# pyrefly: ignore[...]`, `# pyrefly: ignore-errors[...]` |
| `coverage` | tool | `# pragma: no cover`, `# pragma: no branch` |
| `linters` | group | `noqa`, `ruff`, `flake8`, `pylint`, `bandit` |
| `type-checkers` | group | `type-ignore`, `mypy`, `pyright`, `ty`, `pyrefly` |
| `all` | group | every tool above |

`# type: ignore` and `# noqa` are tools of their own because several tools read them:
`tools = ["mypy"]` allows the comments only mypy reads, not the `# type: ignore` that pyright
reads too.

How a comment is judged:

- A directive speaks for one tool or more. `# noqa: E501, EFF101` is a `noqa` part naming `E501`
  and a `heki` part naming `EFF101`. A bare `# noqa` is a bare part of each (where `deny` does not
  cover `noqa`, its `heki` part counts only where it hides a report), and `*` in a
  `# noqa:` list or in `# heki: ignore[*]` is bare for heki.
- A part is denied when `deny` covers its tool and no allow table allows it. A directive with a
  denied part is one report, which names the denied parts only.
- An allow table allows a part when its `tools` cover the part's tool and its `scopes` hold the
  place of the directive. A table without `codes` allows it whatever it names. With `codes`, a
  part is allowed when every code it names is allowed, each by any table that holds the place:
  two tables, one with `E501` and one with `F401`, together allow `# noqa: E501, F401`. A bare
  part silences every code, which no list stands for, so only a table without `codes` allows it.
- The codes are read as the comment's own tool reads them: codes written together are two, as
  Ruff reads `# noqa: F401F841`, and a bandit test ends at the punctuation after it
  (`# nosec B101: reason` names `B101`). bandit drops the words that name no test, a note among
  them: `# nosec B101 this is intentional` names `B101`, and `# nosec this is intentional` names
  none, so it is bare. heki does not model a reader that widens them: pyright drops every report
  on a `# type: ignore[...]` line whatever its codes, and ty reads only its own rule names there.
  A project that runs them and wants comments to name their codes allows their own forms
  (`# pyright: ignore[rule]`, `# ty: ignore[rule]`).
- One comment may hold several directives (`# type: ignore[misc]  # noqa: E501`). Each is judged
  alone, and each denied one is a report at its own `#`. A mypy or pyright comment that sets
  several things holds one directive per setting that relaxes checking:
  `# mypy: allow-untyped-defs, ignore-missing-imports` is two, each with the flag's name as its
  code. A pylint pragma holds one directive per action that turns messages off:
  `# pylint: enable=unused-variable disable=unused-import` is one, for `unused-import`.
- Only comments count: the same text in a string or a docstring never does. Formatter comments
  (`# fmt: off`, `# isort: skip`) and PEP 484 type comments (`# type: int`) silence no check and
  are not read. Nor are the comments that turn checking up (`# pyright: strict`, a mypy flag that
  tightens, `# pylint: enable=`, `# ruff: enable[...]`), except that an `enable` ends a range.

The spellings read, each as its tool documents it:

| Tool | Spellings | Where they reach |
| --- | --- | --- |
| `noqa` | `# noqa`, `#noqa`, `# NOQA:E501,W291`, any case. `# noqa because ...` is bare, and `# noqa : E501` names its codes, as Ruff reads them | the line |
| `ruff` | `# ruff: ignore[CODES]`. `# ruff: disable[CODES]` on its own line. `# ruff: noqa`, `# ruff: noqa: CODES`, and `# ruff: file-ignore[CODES]` on their own line | the line, the next line of code when the comment is on its own line, the lines up to the `# ruff: enable[CODES]` with the same codes at the same indentation, the file |
| `flake8` | `# flake8: noqa`, `# flake8=noqa`, any case, on its own line | the file |
| `pylint` | `disable=`, `disable-msg=`, `disable-next=`, `skip-file`, `disable-all`, each action of a pragma, after `pylint:` anywhere in the comment, a note after another tool's directive included. `=all` is bare, and `disable=all` skips the file | the line, the block when the comment is on its own line (up to an `enable` of its messages at the same indentation, by any name pylint takes for them: id, symbol, old name, category, or checker), the line below the comment, the file |
| `bandit` | `# nosec`, `#nosec`, `# nosec B602, B607`, `# nosec: B101`, test names (`assert_used`) | the line |
| `type-ignore` | `# type: ignore`, `#type:ignore[misc]`, also after another `#` in the comment. On its own line before any statement or docstring, the whole file | the line, the file |
| `mypy` | `# mypy: ignore-errors`, `# mypy: disable-error-code="a, b"`, and the flags that relax checking (`allow-untyped-defs`, `allow-incomplete-defs`, `allow-untyped-calls`, `allow-untyped-decorators`, `allow-any-generics`, `allow-subclassing-any`, `implicit-optional`, `implicit-reexport`, `ignore-missing-imports`, `no-strict-optional`, `no-check-untyped-defs`, `no-warn-return-any`, `no-warn-unused-ignores`, `follow-imports=skip` or `silent`), at the start of a line exactly as `# mypy: `. A flag's name is its code, and its value is read as mypy reads a boolean (`ignore-errors=yes`) | the file |
| `pyright` | `# pyright: ignore`, `# pyright: ignore[rule]`. A comment that starts with `pyright:` and sets `basic`, `standard`, or a rule to anything but `true` or `error` (`reportPrivateUsage=false`). The rule's name is its code | the line, the file |
| `ty` | `# ty: ignore[rule]`. On its own line before any code, the whole file | the line, the file |
| `pyrefly` | `# pyrefly: ignore`, `# pyrefly: ignore[code]`. `# pyrefly: ignore-errors` before any code | the line, the next line of code when the comment is on its own line, the file |
| `coverage` | `# pragma: no cover`, `#pragma:nocover`, `# pragma no cover`, `# PRAGMA: NO COVER`, and the same with `branch`, as coverage's default patterns read them | the line |

Where a comment is judged, which is its report's `qualname` and the place `scopes` must hold:

| Directive | Judged at |
| --- | --- |
| a line directive | its line |
| a next-line directive (`# pylint: disable-next=`, `# ruff: ignore[...]` or `# pyrefly: ignore` on its own line) | the next line of code, so one above a `def` is judged in the function. For pylint, which reads the line below the comment whatever it holds, that line |
| a range (`# pylint: disable=` on its own line, `# ruff: disable[...]`) | its line. In a module body it reaches the functions and classes below it, up to the comment that ends it, or for pylint the end of the block it is written in (an `if` branch, a loop, a `try` clause, a `with`, a `case`, or the expression holding it, such as a list spanning lines). After the body of a branch, a loop or a `try`, pylint measures an `else` that opens with an `if`, a loop, a `try` or a `with` from that statement: a comment above it reaches that statement (its body when it has an `else`), one below it reaches nothing. After the body of a `try` without an `else`, outside its `except` clauses, a comment reaches nothing, and in a `finally`, only one on the line right above its first statement reaches that statement. A pylint message about lines, such as `line-too-long`, reaches to the end of the expression, statement, `except` clause, or `case` instead, so from an `if` branch it reaches the `else` too. A comment below the last statement of a block is not in the block. `scopes` must hold the definitions in reach too: `app.legacy` allows it, `app.legacy.<module>` does not when a definition is in reach |
| a file-level directive | the module (`<module>`), wherever it is written |

A line is in the innermost function, lambda, comprehension, class body, or module body that holds
it. A decorator and the `def` line, a multi-line signature included, are in the function they
define, so `# noqa: PLR0913` on a `def` line is judged in that function. `scopes` entries name
places as a contract's `allowed-*` entries do:

- `app.legacy`: the module's own code, its body included, and none of its submodules.
- `app.legacy.*`: the module and every module below it (`app.legacy.new`), bodies included.
- `app.io.load_untyped`: the function and everything nested in it.
- `app.models.Store`: the class body and its methods. `app.models.Store.save`: that method.
- `app.legacy.<module>`: the module body alone, outside every function and class.
- A name that starts with a class or a function names it in every module (`Store.save`), never
  a part of a module's name (`legacy` does not name `app.legacy`), and globs work as in
  contracts. The forms with a colon (`app.legacy:*`, `app.io:load_untyped`) are a configuration
  error that names the dotted spelling of each.
- An entry that names nothing in the analyzed files allows the comments nowhere. heki warns about
  it as about a contract entry that names nothing
  ([`unmatched-contract-entries`](#rule-selection-toolhekilint)).
- A [function table](contracts/advanced.md#function-tables) of `modules`, `names`, and `exclude`
  selects as in contracts, with what is nested in what it selects:
  `{ modules = ["app.legacy"], exclude = ["app.legacy.<module>"] }` is every function and class of
  `app.legacy` without its body. `subclasses-of`, `decorated-with`, and `methods` are a
  configuration error here, as a comment is judged without the declarations of the project.

The reports, with the table above, for this `app/io.py`:

```python
import yaml  # type: ignore[import-untyped]


def load_untyped(path):  # noqa: PLR0913
    if path is None:  # pragma: no cover
        return None
    import toml  # type: ignore[import-untyped]
    return toml.load(path)
```

```console
$ heki check --output-format concise
app/io.py:1:14: inline-suppression [error] `# type: ignore[import-untyped]` suppresses type checker errors inline
app/io.py:4:26: inline-suppression [error] `# noqa: PLR0913` suppresses linter reports inline
app/io.py:5:23: inline-suppression [error] `# pragma: no cover` excludes code from coverage
```

The `# type: ignore[import-untyped]` in `load_untyped` is allowed. The one at module level is not,
since `scopes` names the function and not the module.

- Each is an `inline-suppression` report at the directive's `#`, an error and exact, with no fix.
  A file-level directive says `in the whole file` in place of `inline`, and one that holds from its
  line on (`# pylint: disable=...` on a line of its own, `# ruff: disable[...]`) says
  `on the lines below it`.
- Its target is the directive in one spelling (`# type: ignore[attr-defined, misc]`,
  `# pylint: disable=unused-import`), so reformatting the comment does not change its baseline
  entry.
- The help says what to do: fix what heki or the linter reports, fix the type error, or test the
  code, or ask a maintainer to allow the comment in `lint.inline-suppressions`. `message` replaces
  it. When an allow table holds the
  place and the tool but not the comment's codes, the help names what is allowed there, each
  code written as its tool reads it (Ruff's codes in upper case):
  ``here only `import-untyped` is allowed: `# type: ignore[import-untyped]` ``.
- A baseline records the reports, so a project can turn the table on, record the comments it has,
  and fail only on new ones. An entry whose comment an allow table now allows matches nothing.
  An entry is the comment's target in its scope, with a count: a comment that replaces a recorded
  one with the same text in the same function passes, whatever it now hides. The
  `--report-suppressed` files of a change and its base show the heki reports it hides
  ([Auditing inline suppressions](adoption.md#auditing-inline-suppressions)). What another
  tool's comment hides is that tool's report, so such a comment that moved shows only in the
  diff.
- [`report-unused-suppressions`](#unused-suppressions) and
  [`require-suppression-codes`](#suppressions-that-name-no-rule) judge heki's codes only, as
  before. Whether another tool still needs its comment is that tool's own check.
- `per-file-ignores` does not take the reports, which belong to no rule. `scopes` does that.
- The language server offers the `# heki: ignore[CODE]` quick fix only where the comment it writes
  cannot be a report: `heki` is not denied, or an allow table without `scopes` allows the comment
  with that code.

A configuration error stops `heki check` with exit code 2 and the position of the key: an unknown
tool or group name (the error lists the names), an unknown key, an allow table without `tools`,
`scopes = []` or `codes = []`, `codes` on a table whose tools name no code (`coverage`, `flake8`),
an allow table none of whose tools `deny` covers, and a bad pattern in `scopes`.
