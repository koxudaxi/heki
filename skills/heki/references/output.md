# Output for programs

The text output is the one to read. Use JSON when you need a field the text leaves out.
`heki check --output-format-json-schema NAME` prints the schema of a format (`check-1`,
`inspect-1`), and [Coding Agents](https://heki.koxudaxi.dev/coding-agents/) describes each field.

## `heki check --output-format json`

A list of diagnostics. `message` says what happens, `help` what to do about it, `path`, `line` and
`column` where, and `related` lists every hop of the call chain. `certainty` is `exact` or
`heuristic`, `contracts` names the contracts a report is of, and `allowed_examples` lists functions
that do the same from a place the contract allows. `blocker` says what stops an automatic fix.

## `heki inspect <function> --output-format json` (experimental)

One object about one function: what it reaches (`effects`, `starts`, `waits`, `imports`), what it
changes and keeps (`changes`, `retains`, `returns`), what it may raise (`raises`), its `callees`
and `callers`, and the `reports` and `contracts` on it.

- `purity` is `pure`, `impure` or `unknown`, with the reasons. `pure` means heki found no effect
  and no change of an input or of shared state, and resolved every call below. A library heki's
  catalog does not list counts as having no effects.
- `purity.unknown_reach.entries` lists the functions heki cannot follow, nearest first. With
  entries, what the function changes may be incomplete.
- A field the configuration does not compute is `null`, with the setting that computes it.
- The keys carry no line numbers, so a diff of the objects before and after an edit shows only what
  changed. Tell the user about a new entry in `effects`, `changes`, `retains` or `returns` unless
  they asked for it.
