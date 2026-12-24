# Output for programs

The text output is the one to read. Use JSON when you need a field the text leaves out.
`heki check --output-format-json-schema NAME` prints the schema of a format (`check-1`,
`inspect-1`), and [Coding Agents](https://heki.koxudaxi.dev/coding-agents/) describes each field.

## `heki check --output-format json`

A list of diagnostics. `message` says what happens, `help` what to do about it, `path`, `line` and
`column` where, and `related` lists every hop of the call chain. `certainty` is `exact` or
`heuristic`, `contracts` names the contracts a report is of, and `blocker` says what stops an
automatic fix.

### A contract report

`allowed_examples`, which the help lists too, holds up to three public functions that do the same
kind of access from a place the contract allows. They show what the owner's API looks like. They are
no replacement to paste: one may mean something else, such as `pay` for a refund. Call one only when
it means what your change means. Otherwise add a function to the owner's module when the contract's
`rationale` allows it, or stop and name the contract's `owner` to the user. In a test, use the
fixture or factory the help names, and do not assert what the fixture has just set.

## `heki inspect <function> --output-format json` (experimental)

One object about one function: what it reaches (`effects`, `starts`, `waits`, `imports`), what it
changes and keeps (`changes`, `retains`, `returns`), what it may raise (`raises`), its `callees`
and `callers`, and the `reports` and `contracts` on it.

- `purity` is `pure`, `impure` or `unknown`. `because` holds the reasons, in the words of an
  effect boundary with `forbid = ["pure"]` (`net`, `global-state`, `mutates-params`), and
  `evidence` the call and the chain to each. `pure` means heki found no I/O, no change of an
  input or of shared state, and no read of the environment or the clock, and resolved every
  call below. `unknown:<library>` names a library the catalog says nothing of.
- `purity.unknown_reach.entries` lists the functions heki cannot follow, nearest first. With
  entries, what the function changes may be incomplete.
- A field the configuration does not compute is `null`, with the setting that computes it.
- The keys carry no line numbers, so a diff of the objects before and after an edit shows only what
  changed. Tell the user about a new entry in `effects`, `changes`, `retains` or `returns` unless
  they asked for it.
