# Editors (LSP)

`heki server` (alias `heki lsp`) is a Language Server Protocol server on stdin / stdout: it shows
heki's diagnostics and fixes while you edit, with the results `heki check` reports. It checks no
types, so run it beside the language server of your type checker, whether that is mypy, Pyright,
Pyrefly, or ty. The Helix example pairs it with Pyright, and the others work the same way.

## Set up your editor

=== "VS Code"

    heki ships no extension of its own: `heki server` speaks LSP, so any generic LSP client
    extension that starts a command for a language runs it. Configure it to run `heki server`
    for `python` documents, for example:

    ```json
    {
      "command": "heki",
      "args": ["server"],
      "languages": ["python"]
    }
    ```

=== "Neovim"

    ```lua
    vim.lsp.config("heki", {
      cmd = { "heki", "server" },
      filetypes = { "python" },
      root_markers = { "pyproject.toml", "heki.toml", ".git" },
    })
    vim.lsp.enable("heki")
    ```

=== "Helix"

    ```toml
    # languages.toml
    [language-server.heki]
    command = "heki"
    args = ["server"]

    [[language]]
    name = "python"
    language-servers = ["pyright", "heki"]
    ```

=== "Zed"

    ```json
    {
      "lsp": {
        "heki": {
          "binary": { "path": "heki", "arguments": ["server"] }
        }
      },
      "languages": {
        "Python": { "language_servers": ["...", "heki"] }
      }
    }
    ```

### The Python environment

The server takes the `python` initialization option, the interpreter the editor selected, for a
project that reads library types
([`[tool.heki.library-types]`](configuration.md#library-types-toolhekilibrary-types)). It comes
before the project's `python` key, as `--python` does on the command line. A project without the
table ignores it. Without the option, the server discovers the environment in its own process
environment, which is the editor's and often has no `VIRTUAL_ENV`. Problems with the environment
are logged as warnings. A path that names no environment is a configuration error, so the project
is not loaded, as for any other configuration error.

### The configuration file

The server takes the `config` initialization option, a path relative to each workspace folder or
absolute, and loads that file for every folder as `heki check --config` does: its `include` files,
contract files and baseline resolve as on the command line. Without the option, the server finds
`pyproject.toml`, `heki.toml` or `.heki.toml` in the folder, as `heki check` does without
`--config`. A missing or invalid file is a configuration error, so the project is not loaded. A
change of the file loads the folder again.

## What the server provides

- Diagnostics for open files, with every hop of a call chain (for example the path from an
  `async def` to `time.sleep`) as related information you can jump to, and a contract report's
  [contract and entry](output-formats.md#where-a-contract-report-points) after them. The message is the
  report's one sentence. Its help, what to do about it, is the last related-information entry
  (`help: ...`) at the diagnostic's own range, the way rust-analyzer shows a `help:` note.
- The message of a [heuristic](precision.md) report ends in `[heuristic]`, and every diagnostic's
  `data.certainty` is `"exact"` or `"heuristic"`. The rule code links to the rule's page
  (`codeDescription`).
- `heki server --heuristic` (or `--no-heuristic`) overrides `lint.heuristic` of the
  configuration, as on the command line.
- Quick fixes for the safe rewrites of the `OPT` rules the configuration selects, and a quick fix that is not preferred
  for the unsafe `MUT118` fix (`heki check --fix --unsafe-fixes`).
- `refactor.rewrite.heki` code actions for the proven-safe size-dependent rewrites. A fix whose
  result would not parse is never offered, as `heki check --fix` refuses it.
- A quick fix that appends `# heki: ignore[CODE]` to the line of any diagnostic, unless a comment
  cannot go there (the line ends inside a string or with a `\` continuation), or the project's
  [`inline-suppressions`](configuration.md#denying-inline-suppressions) could make the comment a
  report: it is `"report"`, or a table that denies `heki` with no allow table that allows the
  comment everywhere (`tools` covering `heki`, no `scopes`, and `codes` naming the rule if given).
- With [`report-unused-suppressions`](configuration.md#unused-suppressions), a quick fix that
  removes the codes of a suppression comment that suppressed nothing, or the whole comment when
  none is left.

Code actions edit the version of the document their diagnostics were computed on:

- while an edit waits for its analysis, none are offered.
- a client that applies versioned workspace edits (`workspaceEdit.documentChanges`) gets them
  with that version, so it rejects them if the document changed meanwhile.

## The same results as `heki check`

- The server reads the same [configuration](configuration.md), including the Ratchet baseline:
  with `baseline` configured, a file shows what `heki check` reports against it (every finding of
  an entry that grew).
- Each workspace folder is a project of its own, checked as `heki check` checks it when run
  in that folder, with the configuration found from there. Folders the client adds or removes
  while it runs are checked or dropped. A file in nested folders shows the diagnostics of the
  innermost folder that has it.
- A file belongs to the project when `heki check` would find it. A file that an ignore file, a
  hidden directory, or `exclude` leaves out is not analyzed, also when it is created or opened.
- A file that does not parse is a module heki knows nothing about until it parses again, as in
  `heki check`: a name in it resolves to nothing in the other files, while a module below it that
  parses is still known.
- A configuration `heki check` rejects (an unknown rule, a contract target that is not
  `Class.attr`, an invalid pattern) is logged as a warning, and the server analyzes nothing until
  it is fixed.
- An option can name what the project does not hold, from the start or after an edit (a class
  pattern of a `lambda-parameters` table whose classes are gone). `heki check` then fails with
  the error and reports nothing, and so does the server: it logs the error as a warning, also at
  start when the module that fails is not open, and the folder shows no diagnostics until an edit
  makes the checks pass again.

One difference is deliberate. When more than ten `async def` boundaries of one certainty and
severity reach the same blocking call, or more than ten loops reach one API in the same helper
(`EFF102`, `EFF103`), `heki check` reports them once, with a count. The server groups them per file,
so the file you edit always shows its own boundary or loop.

## When the server re-analyzes

The server indexes the workspace in the background, then keeps only the per-function effect
summaries in memory. It runs the analyses one at a time, in the order of the editor's messages
(an edit's analysis takes its place when its debounce ends, or earlier if a save, watched-file
change, or dirty close arrives first and flushes the open documents whose edits were waiting for
their debounce), so the diagnostics do not depend on
which analysis happens to start first: of documents opened together, each is analyzed with the
ones opened before it already indexed. The other files an edit affects are analyzed side by side
where none of them changes what the others read, and their results are taken in a fixed order,
so they are the results of analyzing them one at a time. The server judges the rules over the
whole project (the owner contracts, for example) once per round of analyses. If it finds a file
missing or unreadable when checking it again, it drops the file's old definitions and updates
its callers in the same refresh. A decoding error has a report of its own.

The server publishes diagnostics in analysis order whatever the number of threads. When the
editor closes the server's input or goes away without ending the session, the server exits at
once (exit code 1), even with an analysis still running.

| Event | Re-analyzed |
| ----- | ----------- |
| An edit, 250 ms after the last keystroke | the edited file alone |
| A save | any open documents waiting for their debounce delay when the save arrived, the saved file, and the files whose results depend on those edits (below) |
| A file created, changed, or deleted outside the editor (`git checkout`, code generators) | as for a save. Needs a client that supports watching files |
| A change to the configuration or to an ignore file | the whole workspace, indexed again |
| A change to the baseline file, an `include`d file, or the `uv.lock` that [`IMP302`](rules/optional-dependency-at-import-time.md) reads | every file |
| Closing a document with unsaved changes | the file as it is on the disk (or it leaves the project when it was never saved), any other open documents waiting for their debounce delay when the close arrived, and everything that affects |

On a save, the edit reaches other files only through what it changes:

| The edit changes | Also re-analyzed |
| ---------------- | ---------------- |
| a function's effects, the locks it takes (`EFF109`), the objects it uses one operation at a time (`EFF110`), what it returns in a set's order or writes of its parameters (`EFF112`), whether it reaches a call cycle or reports the error being handled and returns an exit status (`EFF114`), or what the object it returns may be (a new one, its argument, or state it keeps, and for `MUT119`, a new container on every return) | its callers, and the functions of a call cycle through it (their effects change with it) |
| a declaration that names resolve through: a re-exported class, a new method or base class, a property getter, a subclass, an offloading decorator, a function becoming an `async def` or a plain `def` (`EFF115`), a generator function or a plain one (`EFF116`), whether a decorator runs the function it decorates (`EFF101`), a pydantic model's validators, or whether a function gives batches (`EFF103`) | every file that resolved names through it |
| a method of a class family | the classes of that family. With `MUT112` selected, every changed method counts: a value stored in `self.<attr>` is reported when a method of the family changes that attribute in place |
| what a function changes of its own containers, or what it does with the generators it calls (`MUT113`, when selected) | the classes of its family with generators suspending inside an iteration of their containers, and those of the generators it calls |
| the writes that leave a `@cached_property` stale (`MUT111`, when selected) | the files reading such a property: whether a read is reported depends on every writer of the class family, wherever it is |
| the states written holding a thread lock, the threads that run each function and the function making every one of those threads, the thread entries with at most one live thread, what each guarded attribute holds (an object its constructor makes, or a class body's), those every call of which holds a lock, or those only construction and the after-fork handlers run, the thread starts of each function (a `start()` of an attribute or a global counts where a function making a thread keeps it there), and the calls on `self` starting a thread in those functions and in the functions making one (`EFF117`, when selected) | every file when the states, their locked writers, the threads that run those writers, or what a guarded attribute holds change. Otherwise the files of the functions that joined or left those sets or whose threads, thread starts or calls starting a thread changed, of the functions an entry runs whose single thread came or went, and of the functions where those threads are made |
| the cancellation checkpoints a function's awaits reach, or whether a call runs under a shield (`EFF118`, when selected) | the callers of the function, as for any effect, and the files of the functions a changed call reaches: whether every call of a function shields it decides its report |
| a function generators are handed to | those generators: whether it iterates them decides where their writes and reads are reported |
| a function's own in-place changes, attribute rebindings, or calls, while its effects stay the same | the files with `MUT108` / `MUT110` / `MUT120` reports above it: a report's call chain ends at the first function whose body makes the change |
| the position of a call site, also when its bytes stay where they were | the files whose call chains show that call site |
| the position of a method's own change of a container | the files whose `MUT113` reports show it |
| the position of an import | the files whose `import-boundaries` chains, `IMP101` cycles, or `IMP102` or `IMP302` chains show it |

Contracts reach further when a function changes its calls:

| Configured | Also re-analyzed | Because |
| ---------- | ---------------- | ------- |
| an ownership or `invalidation` contract | every function below it | whether a function only runs inside allowed callers, or whether its callers announce its writes, depends on all callers above it |
| a contract on calls (`call-owners`, an effect boundary's `forbid-calls`) | every function above it | a call of a target is reported at the callers of the private helper making it, and at the scope functions reaching it |
| an effect boundary, when the function changes its calls of library APIs, or the calls, module attribute reads, and import probes outside the project that a boundary forbids | every function above it | a boundary may allow one API and forbid another of the same effect, counts every call it reaches, and no summary records an access outside the project |
| an effect boundary that skips unknown calls, with `EFF201` selected, when a function changes a call that hands an object of a project class to a helper's untyped parameter that the helper uses (it calls a method on it, reads or writes an attribute of it, or hands it on), or to a parameter whose items the helper stores under a key another parameter holds | every function above it | the boundary still judges what the helper does to an object of the class a call hands it, and a store typed with a union of classes counts for each class only under the keys passed beside an object that may be of it, so a caller whose call hands over another class or another key, or no longer hands one over, is reported differently while no summary changes |
| an `import-boundaries` contract with `reach`, when a file's imports change | every module the contract judges | an importer's report follows the imports of every module its walk reaches, and the walks share one budget |
| `IMP101` selected, when a file's imports change | the files reporting a cycle before and after the change | which modules import each other, and which import closes a group's cycle, depend on the imports of every module |
| `IMP102` selected, when a file's imports, or what its body binds and runs between them, change | the files reporting a failing import before and after the change | which import fails, and for which modules imported first, depends on the imports and the order of the module bodies of every module of the cycle |
| `IMP104` selected, when a file's imports change | the package modules importing development code before and after the change | whether a report is exact depends on whether any module of the package loads modules dynamically or switches imports to lazy ones |
| `IMP302` selected, when a file's imports change | the files reporting an import of a distribution declared only in extras before and after the change | whether a base module loads the import depends on the imports of every module on the way |

Edits that change none of these, such as most comments, stop at the edited file.

### Files outside the editor

When the client supports watching files, the server registers for
`workspace/didChangeWatchedFiles` on:

- Python files (`**/*.{py,pyi}`).
- the configuration: `pyproject.toml`, `heki.toml`, `.heki.toml`, and the summary snapshot of
  `MUT103` and `IMP107`.
- the ignore files: `.gitignore`, `.ignore`, `.hekiignore`.
- TOML files, for the Ratchet baseline.
- the baseline file `baseline` names in the configuration and the files it pulls in with
  `include`, whatever their names and places, inside the workspace or outside (the server asks the
  client to watch those paths, and again when the configuration names other files). While
  `IMP302` runs in a project with extras, the `uv.lock` beside `pyproject.toml` too, there or not.

An open document stays the file's text until it is closed:

- indexing the workspace again keeps documents that were never saved.
- a file deleted on the disk while its document is open stays in the project until the document
  closes.

A deletion the editor reports holds until the file is reported again (created or changed) or
saved, even while the disk still lists the file: on Windows a deleted file stays listed until the
last program holding it open closes it.

## Without an editor: `--watch`

```console
$ heki check --watch
```

- It re-checks the changed files and the files affected by them, with the same incremental
  engine, and prints the full list of diagnostics after every change, compared with the Ratchet
  baseline as `heki check` compares them. With `--output-format json`, each list is one line.
- It prints the warning about a contract that sets `unresolved` to `"report"` or `"unique"` while the rule it reports through is not selected when it loads and again on each reload, where `heki check` prints it once per run.
- It only reports: `--fix`, `--diff`, and `--update-baseline` are ignored, with a warning.
- It reloads everything when the configuration (`pyproject.toml`, `heki.toml`, `.heki.toml`, or
  the `--config` file), a `hatch.toml` (its workspace members), the summary snapshot, the
  baseline, or the `uv.lock` that `IMP302` reads changes. So does a change of the detected source roots (`src/`, `python/`, or the
  directory named after the project appearing, or becoming a package with an `__init__.py`, and a
  workspace member's `pyproject.toml`, source roots, or packages appearing or disappearing) or a
  root `__init__.py` appearing, disappearing, or binding other names once saved: module names below a source
  root, or the imports of a root that is a package, change with the module layout. The server does
  the same.
- What fails once the watch runs (a configuration that no longer parses, a watched path that
  disappears) is reported, and the watch goes on until it is fixed. A check that fails on an
  option an edit made name nothing (a class pattern of a `lambda-parameters` table whose classes
  are gone) prints the error alone, as `heki check` does, until an edit makes the checks pass
  again.
- A file counts as changed when its size, its modification time, or (on Unix) its inode or
  status-change time changes, so a replacement that keeps the modification time is seen too. A
  file stamped within the last two seconds is also compared by content, for file systems whose
  timestamps are coarse.
