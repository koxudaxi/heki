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
iteration, `+`, f-strings, sets and lists built of it, returns, and the calls of the project, to a
use of a pathname:

- a path made of a name or a piece of one: `Path(...)` and the other `pathlib` path classes, `/`,
  `open`, an `os.path` function, the path argument of a catalog call that reads, holds, or
  changes a path (`shutil.copy`, `os.listdir`), and a word of another git command line (a
  pathspec, `f"{rev}:{name}"`).
- a whole name matched with `startswith`, `endswith`, or `fnmatch`: a quoted line starts and
  ends with `"`.

For a listing whose lines hold fields before the name (`--name-status`, `--raw`, `--numstat`,
`status --porcelain`, `ls-files --stage`, `ls-tree`), the name is the last field
(`line.split("\t")[-1]`) or the rest of the line past a column (`line[3:]`). For `log`, `show`,
and `whatchanged` with `--name-only`, which print each commit's lines too unless the format is
empty (`--format=`), a line counts when the code iterates the lines and makes a path of it, not
one it takes at an index or matches (the code matches a line to tell a commit's line from a
name).

A use in the function is reported there. A project function whose parameter reaches a use is
reported where a line is passed to it. Each git command is reported once in a function, at its
first use.

It does not report:

- a command with `-z` (also among one-letter flags, `-zU3`) or `--null`, or one run with
  `-c core.quotepath=off`.
- a command list the code changes after building it (`cmd.append("-z")`), and a parameter left
  out whose default may be a flag.
- output that is only tested for being empty, kept as text, printed, or counted, kept in a set or
  a dict without a lookup of a name, and a command that lists no pathnames (`git rev-parse`,
  `git log --format=%s`, `ls-files --format=...`, `diff --stat`).
- a field of a listing other than the name (`line.split()[1]` of `ls-files --stage`), and a line
  of `log --name-only` taken at an index (the first line is the commit's).
- an item of a list or tuple of several values taken at an index.
- a line looked up `in` other names, or a name looked up `in` the lines: the answer is the same
  for a quoted line unless the other names hold one git quotes, which heki does not know.
- a use on one side of a test of a parameter whose default is `True`, `False`, or `None`
  (`if read: open(name)`): a caller may never run it.
- a use past a test of whether the file exists (`if (root / name).is_file()`, `if not
  os.path.exists(name): continue`): what gets past names a file. The test itself is reported, it
  drops a quoted name.
- a flow the function tests for git's quotes (`line.startswith('"')`, `'"' in line`): it reads
  them.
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
- A generator expression over the lines (`frozenset(line for line in out.splitlines())`), or one
  reading a line it captures (`any(name.startswith(r) for r in roots)`), is not followed.
- A dict keyed by the names is not followed, and neither is a field of a listing with fields
  taken at an index other than the last (`status, name = line.split("\t")`).
- `subprocess.Popen` and `communicate()` are not followed, nor a command line built in a loop
  or through a call.
- `GIT_CONFIG_*` environment variables setting `core.quotepath` are not read.
