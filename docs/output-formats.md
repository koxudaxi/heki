# Output Formats

Every JSON format heki writes has a JSON Schema in the repository, so that CI, governance tools,
and coding agents can check what they read. The schemas are in
[`docs/schemas/`](https://github.com/koxudaxi/heki/tree/main/docs/schemas) and published at
`https://heki.koxudaxi.dev/schemas/<name>.json`, the `$id` of each. They follow JSON Schema draft
2020-12 and are derived from the types that write the output, so they cannot drift from it.
`heki check --output-format-json-schema <name>` prints the same schema.

| Format | Written by | Schema |
| ------ | ---------- | ------ |
| Diagnostics, an array | `heki check --output-format json` | [check-1](schemas/check-1.json) |
| Suppressed reports | `heki check --report-suppressed PATH` | [report-suppressed-1](schemas/report-suppressed-1.json) |
| Effect summary snapshot | `heki snapshot --write`, or `heki snapshot` on stdout | [summary-snapshot-2](schemas/summary-snapshot-2.json), and [version 1](schemas/summary-snapshot-1.json) |
| Ratchet baseline, version 1 | files written before baselines counted sites | [baseline-1](schemas/baseline-1.json) |
| Ratchet baseline, version 2 | files that count sites | [baseline-2](schemas/baseline-2.json) |
| Ratchet baseline, version 3 | `heki check --baseline FILE --update-baseline`, for a version 3 file | [baseline-3](schemas/baseline-3.json) |
| Ratchet baseline, version 4 | `heki check --baseline FILE --update-baseline`, for a version 4 file with [groups](adoption.md#reasons-for-entries) | [baseline-4](schemas/baseline-4.json) |
| Ratchet baseline, version 5 | files written with one inline table per entry | [baseline-5](schemas/baseline-5.json) |
| Ratchet baseline, version 6 | files that name their writer | [baseline-6](schemas/baseline-6.json) |
| Ratchet baseline, version 7 | files whose entries name their contracts | [baseline-7](schemas/baseline-7.json) |
| Ratchet baseline, version 8 | `heki check --baseline FILE --update-baseline` and `heki baseline upgrade`, for a new file and a version 5, 6, 7, or 8 file | [baseline-8](schemas/baseline-8.json) |
| Baseline upgrade changes | `heki baseline upgrade --output-format json` | [baseline-upgrade-1](schemas/baseline-upgrade-1.json) |
| Baseline counts per rule and contract | `heki baseline summary --output-format json` | [baseline-summary-2](schemas/baseline-summary-2.json), and [version 1](schemas/baseline-summary-1.json) |
| Function facts | `heki inspect SYMBOL --output-format json` | [inspect-1](schemas/inspect-1.json) |
| Import facts | `heki inspect --imports MODULE --output-format json` | [inspect-imports-1](schemas/inspect-imports-1.json) |
| Contract summary | `heki inspect --contracts --output-format json` | [inspect-contracts-1](schemas/inspect-contracts-1.json) |
| Rule metadata | `heki rule [CODE] --output-format json`, and the codes heki no longer has with `--removed` | [rule-3](schemas/rule-3.json), and [version 1](schemas/rule-1.json) and [2](schemas/rule-2.json) |
| Assumption A1 hazards | `heki assumptions --json` | [assumptions-1](schemas/assumptions-1.json) |
| Failure of a command | any command, with `--output-format json` | [error-1](schemas/error-1.json) |
| Configuration | `heki.toml` and `[tool.heki]` | [config-1](schemas/config-1.json) |
| Configuration advice | `heki recommend --output-format json` | [recommend-4](schemas/recommend-4.json), and [version 1](schemas/recommend-1.json), [2](schemas/recommend-2.json) and [3](schemas/recommend-3.json) |
| Prompt for a language model | `heki check --generate-prompt --output-format json` | `heki check --output-format-json-schema generate-prompt` |

The baseline and the snapshot are files you commit. A baseline is TOML: its schema describes its
values as JSON, which is what a TOML parser gives. Validate a baseline by parsing it first.
SARIF output (`--output-format sarif`) follows the public
[SARIF 2.1.0](https://docs.oasis-open.org/sarif/sarif/v2.1.0/sarif-v2.1.0.html) schema, which
heki does not copy.

The `github` and `sarif` formats print paths from the root of the checkout, because GitHub
resolves annotations and Code Scanning locations from it: `GITHUB_WORKSPACE` when it is set, else
the top of the Git working tree, else the working directory. Run from `services/payments`, they
print `services/payments/api.py`, not `api.py`. A SARIF location is a relative `uri` with
`uriBaseId` set to `%SRCROOT%`. A file outside the root keeps its absolute `uri`. Every other
format prints paths relative to the working directory.

## Reading heki from a program

An editor panel or a bot that shows heki's reports after a change runs this from the project root:

```console
$ heki check --touched app/users.py app/api.py --output-format json
```

heki analyzes the whole project and prints the reports that touch the named files, also one in
another file whose call chain passes through them. The cache makes the next run shorter.

- stdout is one array, empty when there is nothing to report. When the run cannot start (a
  configuration or path error), stdout has an object with the key `error` in place of the array,
  and the exit code is 2. A named file that cannot be read gives exit code 2 too: the error is on
  stderr, and the array has the reports of the other named files.
- `path`, `line` and `column` are where the reported code starts, and `end_line` and `end_column`
  the position after its last byte, or the start again when a save during the check moved the code.
  Each entry of `related` has the same fields. Lines and columns count from 1, and columns count
  UTF-8 bytes. SARIF output and the [language server](lsp.md) count columns in UTF-16 code units,
  the default of both.
- `severity` says what stops a run: a report that is an `error` makes the exit code 1. A report of a
  contract is an `error` also when its `certainty` is `heuristic`, so do not route reports by
  `certainty` alone. `fail = false` on a contract makes its reports warnings
  ([Failing on a contract](contracts/index.md#failing-on-a-contract)).
- `contracts` names each contract the report is of, by its `kind` (`write-owners`,
  `effect-boundaries`, ...) and its `name`, with the `rationale` and the `owner` its table sets. A
  report of no contract has no such field.
- `allowed_examples` lists functions of the project that do the same kind of access from a place the
  contract allows. They are examples, not a replacement for the reported code.
- `fix` holds the edits of a rewrite, and is `null` for a rule or a report that has none. Its
  `span`s are byte offsets into the analyzed file, so run the check again after any edit before you
  apply another fix.
- A file saved in the middle of an edit gives an `invalid-syntax` report until it parses again.
- A problem of the configuration or the baseline that makes the exit code 1 is a record too, after
  the reports and in the shape of an `invalid-syntax` one: `path` and `line` are where the entry is
  written, and `rule_code` is the setting that judges it (`unmatched-contract-entries`,
  `unused-allowances`, `unchecked-contracts`, `report-unused-suppressions`, `baseline-exact`,
  `baseline-reasons`), `deny-wall-changes` for what that option refuses, or
  `baseline-not-updated` for a refused `--update-baseline`. So `[]` with exit code 1 does not
  occur. What only warns is on stderr alone, as in every format.

For a program that stays open, `heki check --watch --output-format json` checks again after each
change and prints the whole array each time, on one line (JSON Lines): read one result per line.
When it cannot start, the line is the object with `error`, and the exit code is 2. While a later
change leaves the configuration invalid, the line is `[]` and the error is on stderr. An editor
uses the language server, `heki server`.

## Where a contract report points

A report of a contract rule gives, in `contract_locations` of the JSON diagnostics, where the
configuration defines each contract it is of, then the entry of the contract the report is
about, when there is one. For `effect-boundaries` (`EFF201`), `invalidation` (`MUT208`), and
`import-boundaries` (`IMP201`), that is the entry the access matched, glob or module part
included: the `forbid-calls`, `forbid-reads`, or `forbid-writes` entry, or the
`forbid` token, of a boundary. The `targets` entry of an invalidation contract. The
`forbid-imports` pattern of a forbidden import, or the `relative-imports` one of a module
imported by its full name. A report of an access several entries match points at the first,
the one its `target` names. For the other contracts it is the entry whose text is the report's `target` (a
target of `write-owners`, `read-owners`, or `call-owners`, a producer of `readonly-returns`
written without a glob). Each has a `path`, a 1-based `line` and byte `column`, and a
`message` (``write-owners contract `fields` ``, ``` `targets` entry `pkg.m.Model.fields` ```,
with ``from group `name` `` for an entry a group holds). The places are where the file writes the table and the entry: in the main configuration
file, an included one, a defaults table, or a group. SARIF output adds the same places to `relatedLocations`, after the
steps of the report's chain, and the [language server](lsp.md) to its related information. The
places are no part of a baseline key.

## Reports at one place

A contract and a default rule may both report one call or write: `EFF201` says that a boundary
forbids a blocking call, and `EFF101` that the call blocks the event loop. The `full` output of
`heki check` prints reports at one place with the same call chain as one entry when one of them is
of a contract: the first line of each report with its own help under it, then the source line and
the chain once.

```console
$ heki check
app/pages.py:5:12: EFF101 (async-blocking-call) [error] `app.loader.load_title` always runs the waiting call `requests.get` on the event loop (1 call down, on every path)
  = help: offload it with `asyncio.to_thread`, or use an async client
app/pages.py:5:12: EFF201 (effect-boundary-violation) [error, heuristic] `show` reaches blocking-net (`requests.get` via `app.loader.load_title`), which effect boundary `pages` forbids
  |
5 |     return load_title(url)
  |            ^
  = related: app/pages.py:5:12: `show` calls `app.loader.load_title`
  = related: app/loader.py:5:12: `load_title` calls `requests.get`

Found 2 error(s) in 2 file(s) (1 heuristic).
```

Every other format has each report apart. The summary, the exit code, suppression comments and
baselines go by reports: this run found two.

## What an effect boundary cannot judge

An effect boundary with `unresolved = "report"` reports, under `EFF201`, the calls, writes, and
reads it cannot judge in a scope function's reach, one report per kind
(`<boundary>:unresolved-calls`, `<boundary>:unresolved-writes:<attribute>`,
`<boundary>:unresolved-reads:<attribute>`) at the first one. In
the JSON diagnostics, `unresolved_sites` of such a report lists every site it stands for, ordered by
`path`, `line`, and `column`, with `function`, the function holding the site by its fully
qualified name. `sites` is the number of listed sites and is written only above one: a report
without `sites` stands for one site. A call has:

- `callee`: the method or value called (`get` of `table.get(...)`), `null` for a value computed in
  place (`make()(...)`), or for a body heki does not follow, that function's full name.
- `reason`: why heki does not follow it. For a call it resolves to no function, the reasons
  `heki recommend` gives: `unannotated-parameter`, `lambda-parameter` (a parameter of a lambda, which no
  annotation can type: type the parameter of the callable it is passed to, or give its classes in a
  `lambda-parameters` table), `unpassed-lambda-parameter` (the same for a lambda that is no argument of a
  call: use a named function with an annotated parameter), `unresolved-annotation`, `any-value`,
  `callable-value`, `unbound-name`, `unlisted-protocol`, `call-result`, `attribute`,
  `computed-name`, `too-many-implementations`, `unknown-member`, or `untyped-value`. For a call
  of a function whose body heki does not model (`eval`, a body too large), `unmodeled-body`. For
  one only a stub declares, `stub-body`. A scope function whose own body is one of these is
  listed at its definition, as its own `function` and `callee`. For a method no project class
  implements, `unimplemented-method`. For an access of an attribute that runs code heki does not
  follow (a property with a setter), `attribute-access`, with the attribute as `callee`. A report
  of the token `unknown` (`<boundary>:unknown:<library>`)
  lists its calls the same way, with the reason `uncatalogued`.
- `parameter`: the parameter a reason is about (`unannotated-parameter`, `lambda-parameter`, `unpassed-lambda-parameter`, `unresolved-annotation`),
  else `null`.

A write has `attribute` (`null` for a name computed at run time, `setattr(obj, name, v)`) and
`kind`, as `heki inspect` names write kinds (`direct_attr`, `set_attr`, `container_mut`, ...).

A read has `attribute` (`null` for a name heki cannot read, `getattr(obj, name)`,
`vars(obj).pop(name)`), `kind` (`direct_attr`, `get_attr`, `has_attr`, or `dict_direct` for an
item of `__dict__` or `vars(obj)`, or either used whole), and `access`, always `read`: the field
that tells a read from a write, which has no `access`.

```json
"unresolved_sites": [
  {"path": "pkg/m.py", "line": 7, "column": 9, "function": "pkg.m.run",
   "callee": "strip", "reason": "unannotated-parameter", "parameter": "text"},
  {"path": "pkg/m.py", "line": 9, "column": 5, "function": "pkg.m.run",
   "callee": "fn", "reason": "unannotated-parameter", "parameter": "fn"}
]
```

The list holds the sites the walk from the scope function records: the code behind a call heki
does not follow is not in it. A site several scope functions reach is listed in each of their
reports. Other diagnostics have no `unresolved_sites`, and the text output, SARIF, and the
language server do not show the list. A baseline entry keys such a report by its target, which
names no site, and counts its sites.

## Versions

The version of a format is part of its schema name. A format with a `version` or
`schema_version` field (the snapshot, the suppressed report, the baselines, `heki inspect`,
`heki recommend`, `heki baseline summary`) writes the number its schema is named by. The others (the diagnostics, the rule
metadata, the assumptions, the failure object) have no field and are known by the schema name.

- A change that breaks a reader, such as a field that is removed, renamed, or changes meaning,
  or a value a reader would not expect, makes the next version: a new schema file with the next
  number, and a new `version` where the format has the field. It is listed under Breaking
  changes in the release notes. The files of the earlier versions stay published.
- A field that is added is not breaking. The schema of the version gains the property, and the
  release notes list it. The schemas forbid properties they do not list, because they describe
  what this release writes. A reader should ignore fields it does not know.
- A baseline is read in every version. `heki check --update-baseline` writes a new file, and a
  version 5, 6, or 7 file, as version 8, and a file before version 5 as version 3 or 4, in its table
  layout. A file keeps the meaning of its version until then.
