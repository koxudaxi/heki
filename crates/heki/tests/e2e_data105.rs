//! `DATA105` (`quoted-git-pathnames`) end to end: a line of git's output listing pathnames
//! without `-z` used as a file's name, run inline (`subprocess.run(...).stdout`,
//! `subprocess.check_output`) and through the project's wrappers (`*args`, a list parameter, a
//! returned `CompletedProcess`), followed through `decode`, `strip`, `split`, `splitlines`,
//! slices, items, iteration, `+`, a helper returning its argument, comprehensions in both forms,
//! and a helper using its parameter as a path. The uses are a path made of it, `os.path`, `open`,
//! a word of another git command, `startswith`, for whole names, the last field, and the
//! lines of `log` iterated. And the shapes left silent: `-z` (also bundled), a command list
//! changed after it is built, a default `-z`, `core.quotepath` turned off, commands listing no
//! pathnames, output tested for being empty, counted, printed, kept in a set or a dict, looked
//! up `in` other names, or only
//! read for its exit status, other fields, the commit line of `log` at an index, an item of a
//! tuple of several values, a use under a flag, a flow tested for quotes, a command line heki
//! cannot read, and a value through a call heki cannot resolve. Every line
//! marked `# DATA105` in the sources is reported, and no other.

mod common;

use common::Project;
use serde_json::Value;

const WRAPPERS: &str = r#"import subprocess
from pathlib import Path


def _git(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, text=True, check=True
    ).stdout


def _git_list(root: Path, args: list[str]) -> str:
    return subprocess.check_output(["git", "-C", str(root), *args], text=True)


def _run(root: Path, *args: str) -> "subprocess.CompletedProcess[str]":
    return subprocess.run(["git", *args], cwd=root, capture_output=True, text=True)


def _git_unquoted(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-c", "core.quotePath=false", *args], cwd=root, capture_output=True, text=True
    ).stdout


def _clean(text: str) -> str:
    return text.strip()


def _read(root: Path, name: str) -> str:
    return (root / name).read_text()
"#;

const REPORTED: &str = r#"import os
import subprocess
from pathlib import Path

from pkg.wrappers import _clean, _git, _git_list, _read, _run


def changed_tests(root: Path, base: str) -> list[str]:
    names = _git(root, "diff", "--name-only", base).splitlines()
    return [name for name in names if (root / name).is_file()]  # DATA105


def tracked_files(root: Path) -> list[Path]:
    out = subprocess.run(["git", "ls-files"], cwd=root, capture_output=True, text=True).stdout
    files = []
    for line in out.splitlines():
        files.append(Path(line))  # DATA105
    return files


def first_lines(root: str) -> list[str]:
    out = subprocess.check_output(["git", "grep", "-l", "TODO"], cwd=root)
    heads = []
    for name in out.decode().splitlines():
        with open(os.path.join(root, name)) as fh:  # DATA105
            heads.append(fh.readline())
    return heads


def tracked(root: Path, name: str) -> bool:
    return name in set(_git(root, "ls-files").split("\n"))


def restage(root: Path) -> list[int]:
    codes = []
    for name in _git_list(root, ["diff", "--cached", "--name-only"]).split():
        codes.append(subprocess.run(["git", "add", name], cwd=root).returncode)  # DATA105
    return codes


def changed_docs(root: Path) -> list[str]:
    proc = _run(root, "diff", "--name-only", "HEAD")
    return [n for n in proc.stdout.splitlines() if n.startswith("docs/")]  # DATA105


def sources_with(root: Path, word: str) -> list[str]:
    names = _git(root, "grep", "-l", word).splitlines()
    return [_read(root, name) for name in names]  # DATA105


def untracked(root: str) -> list[str]:
    out = subprocess.check_output(["git", "status", "-u", "--porcelain"], cwd=root).decode()
    found = []
    for line in out.splitlines():
        if line.startswith("??"):
            found.append(os.path.join(root, line[3:]))  # DATA105
    return found


def python_files(root: Path) -> list[Path]:
    out = _git(root, "ls-files") + _git(root, "ls-files", "--others", "--exclude-standard")
    return [Path(f) for f in out.split() if f.endswith(".py")]  # DATA105


def renamed(root: Path) -> list[str]:
    lines = _clean(_git(root, "diff", "--name-status", "HEAD")).splitlines()
    return [os.path.basename(line.split("\t")[-1]) for line in lines]  # DATA105


def is_tracked(root: Path, name: str) -> bool:
    listed = _git(root, "ls-files").splitlines()
    return name in listed


def touched(root: Path) -> list[Path]:
    out = _git(root, "log", "--name-only", "--format=%H", "-5")
    return [root / line for line in out.splitlines() if line]  # DATA105


def first_changed(root: Path, rev: str) -> Path:
    return root / _git(root, "show", "--name-only", "--format=", rev).splitlines()[0]  # DATA105


def porcelain_names(root: Path) -> list[Path]:
    out = _git(root, "status", "--porcelain")
    return [root / line.split()[-1] for line in out.splitlines()]  # DATA105
"#;

const SILENT: &str = r#"import ast
import subprocess
from pathlib import Path

from pkg.wrappers import _git, _git_unquoted
from somewhere import normalize

GIT_FLAGS = ["--no-pager"]


def changed_tests_z(root: Path, base: str) -> list[str]:
    names = _git(root, "diff", "--name-only", "-z", base).split("\0")
    return [name for name in names if name and (root / name).is_file()]


def tracked_unquoted(root: Path) -> list[Path]:
    return [Path(line) for line in _git_unquoted(root, "ls-files").splitlines()]


def top(root: Path) -> Path:
    return Path(_git(root, "rev-parse", "--show-toplevel").strip())


def subjects(root: Path) -> set[str]:
    return set(_git(root, "log", "--format=%s").splitlines())


def commits_and_names(root: Path) -> set[str]:
    return set(_git(root, "log", "--name-only", "--format=%H").splitlines())


def any_change(root: Path) -> bool:
    return bool(_git(root, "status", "--porcelain"))


def count(root: Path) -> int:
    return len(_git(root, "ls-files").splitlines())


def show(root: Path) -> None:
    print(_git(root, "diff", "--name-only"))


def clean(root: Path) -> bool:
    return subprocess.run(["git", "diff", "--quiet"], cwd=root).returncode == 0


def untracked_lines(root: Path) -> list[str]:
    out = _git(root, "status", "--porcelain")
    return [line for line in out.splitlines() if line.startswith("??")]


def flagged(root: Path) -> list[Path]:
    out = subprocess.run(["git", *GIT_FLAGS, "ls-files"], cwd=root, capture_output=True, text=True).stdout
    return [Path(line) for line in out.splitlines()]


def shell(root: Path) -> list[Path]:
    out = subprocess.run("git ls-files", shell=True, cwd=root, capture_output=True, text=True).stdout
    return [Path(line) for line in out.splitlines()]


def normalized(root: Path) -> list[Path]:
    return [Path(normalize(line)) for line in _git(root, "ls-files").splitlines()]


def appended(root: Path) -> list[Path]:
    cmd = ["git", "ls-files"]
    cmd.append("-z")
    out = subprocess.check_output(cmd, cwd=root, text=True)
    return [Path(p) for p in out.split("\0") if p]


def extended(root: Path) -> list[Path]:
    cmd = ["git", "ls-files"]
    args = cmd
    args += ["-z"]
    out = subprocess.check_output(cmd, cwd=root, text=True)
    return [Path(p) for p in out.split("\0") if p]


def _listing(root: Path, flag: str = "-z") -> str:
    return _git(root, "ls-files", flag)


def defaulted(root: Path) -> list[Path]:
    return [Path(p) for p in _listing(root).split("\0") if p]


def bundled(root: Path) -> list[Path]:
    return [Path(p) for p in _git(root, "diff", "-zU3", "--name-only").split("\0") if p]


def objects(root: Path, cache: Path) -> list[Path]:
    return [cache / oid for oid in _git(root, "ls-files", "--format=%(objectname)").splitlines()]


def stat(root: Path) -> list[Path]:
    return [root / line for line in _git(root, "diff", "--stat").splitlines()]


def staged_blobs(root: Path, cache: Path) -> list[Path]:
    return [cache / line.split()[1] for line in _git(root, "ls-files", "--stage").splitlines()]


def status_codes(root: Path) -> set[str]:
    return {line[:2] for line in _git(root, "status", "--porcelain").splitlines() if line.startswith("A")}


def last_commit(root: Path, cache: Path) -> Path:
    return cache / _git(root, "log", "-1", "--format=%H", "--name-only").splitlines()[0]


def manifest(root: Path) -> None:
    for line in _git(root, "ls-files").splitlines():
        record = ("manifest.txt", line)
        with open(record[0], "a") as fh:
            print(record[1], file=fh)


def _unquote(line: str) -> str:
    if line.startswith('"'):
        return ast.literal_eval(line).encode("latin1").decode()
    return line


def display(root: Path) -> None:
    for line in _git(root, "ls-files").splitlines():
        print(_unquote(line))


def _emit(line: str, read: bool = False) -> None:
    if read:
        print(Path(line).read_text())
    else:
        print(line)


def preview(root: Path) -> None:
    for line in _git(root, "ls-files").splitlines():
        _emit(line, read=False)


def distinct(root: Path) -> int:
    return len(set(_git(root, "ls-files").splitlines()))


def sizes(root: Path) -> dict[str, int]:
    return {name: len(name) for name in _git(root, "ls-files").splitlines()}


def skip_quoted(root: Path) -> list[Path]:
    return [Path(n) for n in _git(root, "ls-files").splitlines() if not n.startswith('"')]
"#;

/// More command lines, wrappers, and uses, reported and left silent, each line reported marked.
const SHAPES: &str = r#"import fnmatch
import os
import shutil
import subprocess
from pathlib import Path

from pkg.wrappers import _git, _git_list

NUL = "-z"


class Repo:
    def __init__(self, root: Path) -> None:
        self.root = root

    def git(self, *args: str) -> str:
        return subprocess.check_output(["git", "-C", str(self.root), *args], text=True)

    def staged(self) -> list[Path]:
        return [self.root / n for n in self.git("diff", "--cached", "--name-only").splitlines()]  # DATA105


def _sh(root: Path, *args: str) -> str:
    return subprocess.check_output([*args], cwd=root, text=True)


def found(root: Path) -> list[Path]:
    return [Path(p) for p in _sh(root, "find", ".", "-name", "*.py").splitlines()]


class Lister:
    def __init__(self, root: Path) -> None:
        self.root = root
        self.cmd: list[str] = []

    def names(self) -> list[Path]:
        cmd = ["git", "ls-files"]
        self.cmd = cmd
        out = subprocess.check_output(cmd, cwd=self.root, text=True)
        return [Path(n) for n in out.splitlines()]


def _names(root: Path, split: bool) -> list[str] | str:
    out = _git(root, "diff", "--name-only")
    if split:
        return out.splitlines()
    return out


def changed_sources(root: Path) -> list[str]:
    return [(root / name).read_text() for name in _names(root, True)]  # DATA105


def _diff_names(root: Path, rev: str) -> str:
    return subprocess.check_output(["git", "diff", "--name-only", rev], cwd=root, text=True)


def _merge_base(root: Path) -> str:
    return subprocess.check_output(["git", "merge-base", "HEAD", "main"], cwd=root, text=True)


def against_head(root: Path) -> list[Path]:
    return [root / n for n in _diff_names(root, "HEAD").splitlines()]  # DATA105


def against(root: Path, rev: str) -> list[Path]:
    return [root / n for n in _diff_names(root, rev).splitlines()]  # DATA105


def against_merge_base(root: Path) -> list[Path]:
    return [root / n for n in _diff_names(root, _merge_base(root)).splitlines()]  # DATA105


def _lines(root: Path, args: list[str]) -> list[str]:
    return _git_list(root, args).splitlines()


def listed_sources(root: Path) -> list[str]:
    return [(root / n).read_text() for n in _lines(root, ["ls-files", "src"])]  # DATA105


def _args() -> list[str]:
    return ["ls-files"]


def from_helper(root: Path) -> list[Path]:
    return [Path(n) for n in _git_list(root, _args()).splitlines()]


def todo_files(root: Path) -> list[str]:
    return [(root / n).read_text() for n in _git(root, "grep", "-il", "todo").splitlines()]  # DATA105


def with_option(root: Path, option: str) -> list[Path]:
    out = subprocess.check_output(["git", option, "ls-files"], cwd=root, text=True)
    return [Path(n) for n in out.splitlines()]


def env_config(root: Path) -> list[Path]:
    out = subprocess.check_output(["git", "--config-env=core.quotepath=QP", "ls-files"], cwd=root, text=True)
    return [Path(n) for n in out.splitlines()]


def no_pager(root: Path) -> list[Path]:
    out = subprocess.check_output(["git", "--no-pager", "diff", "--name-only"], cwd=root, text=True)
    return [Path(n) for n in out.splitlines()]  # DATA105


def concatenated(root: Path) -> list[Path]:
    base = ["git", "-C", str(root)]
    out = subprocess.check_output(base + ["diff", "--name-only"], text=True)
    return [Path(n) for n in out.splitlines()]  # DATA105


def joined(root: Path) -> list[Path]:
    out = subprocess.check_output(["git", "ls-files"] + _args(), cwd=root, text=True)
    return [Path(n) for n in out.splitlines()]


def nul_default(root: Path, flag: str = NUL) -> list[Path]:
    return [Path(p) for p in _git(root, "ls-files", flag).split("\0") if p]


def numstat(root: Path) -> list[Path]:
    return [root / line.split("\t")[-1] for line in _git(root, "diff", "--numstat").splitlines()]  # DATA105


def log_status(root: Path) -> list[Path]:
    return [root / line.split("\t")[-1] for line in _git(root, "log", "--name-status").splitlines()]


def _maybe_remove(line: str, dry_run: bool = False) -> None:
    if not dry_run:
        Path(line).unlink()


def remove_untracked(root: Path) -> None:
    for line in _git(root, "ls-files", "--others").splitlines():
        _maybe_remove(line)


def either(root: Path, nul: bool) -> list[Path]:
    cmd = ["git", "ls-files", "-z"] if nul else ["git", "ls-files"]
    out = subprocess.check_output(cmd, cwd=root, text=True)
    return [Path(p) for p in out.split("\0") if p]


def scoped(root: Path, opts: list[str], path: Path) -> list[Path]:
    out = subprocess.check_output(["git", *opts, "ls-files", str(path)], cwd=root, text=True)
    return [Path(n) for n in out.splitlines()]


def patched(root: Path) -> list[Path]:
    cmd = ["git", "ls-files", "--cached"]
    cmd[2] = "-z"
    return [Path(p) for p in subprocess.check_output(cmd, cwd=root, text=True).split("\0") if p]


def unpacked(root: Path) -> list[Path]:
    parts = [root, "ls-files"]
    return [Path(n) for n in _git(*parts).splitlines()]


def between(root: Path, revs: list[str]) -> list[Path]:
    return [root / n for n in _git(root, "diff", *revs, "--name-only").splitlines()]


def keyword_args(root: Path) -> list[Path]:
    out = subprocess.run(args=["git", "ls-files"], cwd=root, capture_output=True, text=True).stdout
    return [Path(n) for n in out.splitlines()]  # DATA105


def copied(root: Path) -> list[Path]:
    names = [*_git(root, "ls-files").splitlines()]
    return [Path(n) for n in names]  # DATA105


def plain_names(root: Path) -> list[Path]:
    return [Path(n) for n in _git(root, "ls-files").splitlines() if '"' not in n]


def joined_paths(root: str) -> list[Path]:
    return [Path(f"{root}/{n}") for n in _git(Path(root), "ls-files").splitlines()]  # DATA105


def top_dirs(root: Path) -> set[Path]:
    return {root / n.partition("/")[0] for n in _git(root, "ls-files").splitlines()}  # DATA105


def python_names(root: Path) -> list[str]:
    return [n for n in _git(root, "ls-files").splitlines() if fnmatch.fnmatch(n, "*.py")]  # DATA105


def gathered(root: Path) -> list[str]:
    names: list[str] = []
    names.extend(_git(root, "diff", "--name-only").splitlines())
    return [(root / n).read_text() for n in names]  # DATA105


def backed_up(backup: Path) -> None:
    for n in subprocess.check_output(["git", "ls-files"], text=True).splitlines():
        shutil.copy(src=n, dst=backup)  # DATA105


def _existing(root: Path) -> list[str]:
    return [n for n in _git(root, "ls-files").splitlines() if n and (root / n).is_file()]  # DATA105


def opened_existing(root: Path) -> list[str]:
    return [(root / n).read_text() for n in _existing(root)]


def skipped_missing(root: Path) -> list[str]:
    texts = []
    for n in _git(root, "ls-files").splitlines():
        if not os.path.exists(n):  # DATA105
            continue
        texts.append(Path(n).read_text())
    return texts


def _split(out: str, width: int) -> list[str]:
    if width > 0:
        return out.splitlines()
    return out.split("\n")


def split_either_way(root: Path) -> list[str]:
    return [(root / n).read_text() for n in _split(_git(root, "ls-files"), 0)]  # DATA105


def _maybe_split(out: str, width: int) -> list[str] | str:
    if width > 0:
        return out.splitlines()
    return out


def split_or_not(root: Path) -> list[str]:
    return [(root / n).read_text() for n in _maybe_split(_git(root, "ls-files"), 0)]
"#;

const SOURCES: &[(&str, &str)] = &[
    ("pkg/wrappers.py", WRAPPERS),
    ("pkg/reported.py", REPORTED),
    ("pkg/silent.py", SILENT),
    ("pkg/shapes.py", SHAPES),
];

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "");
    for (rel, text) in SOURCES {
        p.write(rel, text);
    }
    p
}

/// The tier of every report until the rule's certification (docs/precision.md): the rule is
/// select-only and heuristic, and every report it makes has all its premises established.
const TIER: &str = "heuristic";

/// The diagnostics of a run selecting `DATA105` besides the default rules.
fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json", "--extend-select", "DATA105"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn data105(diags: &[Value]) -> Vec<&Value> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "DATA105")
        .collect()
}

/// `(path, line)` of every `DATA105` diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = data105(diags)
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

/// `(path, line)` of every line marked `# DATA105` in the sources.
fn marked() -> Vec<(String, u64)> {
    let mut out: Vec<(String, u64)> = SOURCES
        .iter()
        .flat_map(|(rel, text)| {
            text.lines()
                .zip(1u64..)
                .filter(|(line, _)| line.ends_with("# DATA105"))
                .map(|(_, n)| ((*rel).to_owned(), n))
        })
        .collect();
    out.sort();
    out
}

fn message_at<'d>(diags: &'d [Value], path: &str, line: u64) -> &'d str {
    data105(diags)
        .into_iter()
        .find(|d| d["path"] == path && d["line"] == line)
        .unwrap_or_else(|| panic!("no DATA105 at {path}:{line}"))["message"]
        .as_str()
        .unwrap()
}

#[test]
fn the_lines_of_a_quoted_listing_used_as_names_are_reported() {
    let p = project("data105_shapes");
    let diags = diagnostics(&p, &[]);
    assert_eq!(found(&diags), marked());
    assert!(
        data105(&diags)
            .iter()
            .all(|d| d["severity"] == "warning" && d["certainty"] == TIER)
    );
}

/// Before Python 3.12 a comprehension runs in a function of its own: the line reaches the use
/// through the call of that function, at the same line.
#[test]
fn a_comprehension_in_its_own_function_is_followed_the_same() {
    let p = project("data105_py311");
    let diags = diagnostics(&p, &["--target-version", "py311"]);
    assert_eq!(found(&diags), marked());
    assert!(
        message_at(&diags, "pkg/reported.py", 48)
            .contains("is used as a pathname in this comprehension"),
        "{diags:?}"
    );
}

#[test]
fn a_report_names_the_command_where_it_runs_and_the_use() {
    let p = project("data105_messages");
    let diags = diagnostics(&p, &["--target-version", "py312"]);
    assert_eq!(
        message_at(&diags, "pkg/reported.py", 17),
        "a line of `git ls-files` output (run at line 14) is used as a path here: without `-z`, \
         git writes a name holding a byte above 0x7f, `\"`, `\\` or a control character in \
         quotes, its bytes as octal escapes (`\"tests/caf\\303\\251.py\"`), so the line does not \
         name the file"
    );
    assert!(message_at(&diags, "pkg/reported.py", 10).starts_with(
        "a line of `git diff --name-only` output (run by `_git`, called at line 9) is used as \
             a path here:"
    ));
    assert!(message_at(&diags, "pkg/reported.py", 43).contains(
        "`git diff --name-only` output (run by `_run`, called at line 42) is matched here as a \
             pathname:"
    ));
    assert!(
        message_at(&diags, "pkg/reported.py", 48)
            .contains("is passed to `_read`, which uses it as a pathname:")
    );
    let report = data105(&diags)
        .into_iter()
        .find(|d| d["line"] == 17)
        .unwrap();
    assert_eq!(
        report["help"].as_str(),
        Some("add `-z` to the git command and split its output on `\"\\0\"`")
    );
}

#[test]
fn a_suppression_comment_silences_a_report() {
    let p = Project::new("data105_noqa");
    p.write("pkg/__init__.py", "").write(
        "pkg/main.py",
        "import subprocess\nfrom pathlib import Path\n\n\ndef tracked(root):\n    out = subprocess.check_output([\"git\", \"ls-files\"], cwd=root, text=True)\n    return [Path(line) for line in out.splitlines()]  # heki: ignore[DATA105]\n",
    );
    assert_eq!(found(&diagnostics(&p, &[])), vec![]);
}

#[test]
fn the_rule_runs_only_when_selected() {
    let p = project("data105_off");
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let default: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(found(&default), vec![]);
    assert_eq!(found(&diagnostics(&p, &["--ignore", "DATA105"])), vec![]);
    let named = diagnostics(&p, &["--select", "quoted-git-pathnames"]);
    assert_eq!(found(&named), marked());
}

#[test]
fn heki_rule_explains_it() {
    let p = Project::new("data105_rule");
    let (code, stdout, _) = p.heki(&["rule", "DATA105", "--full"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("quoted-git-pathnames"));
    assert!(stdout.contains("Quoted listing"));
    assert!(!stdout.contains("experimental"), "{stdout}");
}

/// The premise-stripping counterexamples run on CPython (`tests/difftest/`): the base shapes
/// are reported, and no counterexample is.
#[test]
fn counterexamples_of_each_premise_are_not_reported() {
    let p = Project::new("data105_counterexamples");
    let source = std::fs::read_to_string(
        common::repo_root().join("tests/difftest/quoted_git_pathnames_counterexamples.py"),
    )
    .unwrap();
    p.write("cases.py", &source);
    let diags = diagnostics(&p, &[]);
    let reported: Vec<(&str, &str)> = data105(&diags)
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reported,
        vec![("found_files", TIER), ("selected_tests", TIER)],
        "{diags:#?}"
    );
}
