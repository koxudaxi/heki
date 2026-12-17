## What it does
Checks for a line of git's output listing pathnames, read without `-z`, used as the name of a
file. Without `-z`, git writes a pathname holding a byte above 0x7f, a `"`, a `\`, or a control
character in quotes, with its bytes as octal escapes: `tests/test_café.py` prints as
`"tests/test_caf\303\251.py"`. That line names no file. The rule is opt-in until its
certification: enable it with `--extend-select DATA105` or `extend-select = ["DATA105"]`.

The commands listing pathnames are `git diff`, `diff-index`, `diff-files`, `diff-tree`, `log`,
`show`, and `whatchanged` with `--name-only`, `--name-status`, `--raw`, `--numstat`, or
`--stat`, `git ls-files`, `git ls-tree`, `git status` with `--porcelain` or `--short`,
`git grep` with `-l`, `-L`, or `--name-only`, `git check-ignore`, and `git check-attr`. heki reads
the command line where the program reads the output: the standard output a
`subprocess.run(...)` returns in `stdout`, or `subprocess.check_output(...)` returns, of a list
of words written in the call or handed to it by the project's own wrapper
(`_git(root, "diff", "--name-only", base)` with `def _git(root, *args)` running
`["git", "-C", str(root), *args]`).

heki follows the output through `decode`, `strip`, `split` and `splitlines`, items, slices,
iteration, `+`, f-strings, lists built of it, returns, and the calls of the project, to a use of a
pathname:

- a path made of a line or a piece of one: `Path(...)` and the other `pathlib` path classes, `/`,
  `open`, an `os.path` function, and the path argument of a catalog call that reads, holds, or
  changes a path (`shutil.copy`, `os.listdir`).
- for a listing whose lines are whole pathnames (`--name-only`, `ls-files`, `grep -l`,
  `check-ignore`), a line kept as a set member or a dict key, a line looked up `in` a container or
  a name looked up `in` the lines, and `startswith`, `endswith`, and `fnmatch`.

A use in the function is reported there. A project function whose parameter reaches a use is
reported where a line is passed to it. Each git command is reported once in a function, at its
first use.

It does not report:

- a command with `-z` or `--null`, or one run with `-c core.quotepath=off`.
- output that is only tested for being empty, kept as text, printed, or counted, and a command
  that lists no pathnames (`git rev-parse`, `git log --format=%s`).
- a line of a listing with other fields (`--name-status`, `status --porcelain`) used where a
  whole line is the name (a set, `startswith`): the code reads a field of it first.
- a command line heki cannot read: a word before the subcommand that is no literal, any number
  of words heki does not know (`*flags` from a caller it cannot see), a shell command string.
- a value that passes through a call heki cannot resolve.

## What a report states
A report states that git, run without `-z` and without `core.quotepath` turned off, writes a
listing of pathnames, and that a line of it reaches a use of a file's name, where a quoted name
does not match the file.

Its premises:

- **Quoted listing**: the program is `git`, the subcommand and the flag listing pathnames are
  literal on every caller on the way, no word asks for `-z`, `--null`, `-q`, or `-c
  core.quotepath=off`, and every other word heki does not know stands for one operand.
  Established.
- **Used as a name**: the line, or a piece of it, reaches a use of a pathname through steps
  heki follows. Established.

Not part of the claim: whether the repository holds a name git quotes, and a configuration of
the machine turning `core.quotepath` off (a user's global configuration turns it off on one
machine, not on another).

## Why is this bad?
A name with an accent, a space at the end, or a quote in it is skipped or fails: the file is
never found, a test selection misses the changed test, or a lookup in the set of tracked files
answers no.

## Example
```python
import subprocess
from pathlib import Path


def _git(root: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True, check=True).stdout


def changed_tests(root: Path, base: str) -> list[str]:
    names = _git(root, "diff", "--name-only", base).splitlines()
    return [name for name in names if (root / name).is_file()]  # DATA105
```

Use instead:
```python
def changed_tests(root: Path, base: str) -> list[str]:
    names = _git(root, "diff", "--name-only", "-z", base).split("\0")
    return [name for name in names if name and (root / name).is_file()]
```

## Fix safety
No automatic fix: the split changes with `-z`.

## Known limitations
- A generator expression over the lines (`frozenset(line for line in out.splitlines())`) is not
  followed.
- `subprocess.Popen` and `communicate()` are not followed, nor a command line built in a loop
  or through a call.
- `GIT_CONFIG_*` environment variables setting `core.quotepath` are not read.
