//! The oracle of the cache of `heki check`: after each edit of a project, a run with the cache
//! the earlier runs left (which restores their analysis and analyzes again what the edit
//! changed) prints, byte for byte, what a run with no cache prints, in the text and the JSON
//! output, and exits alike. Each step also says which way the cached run took
//! (`HEKI_CACHE_TRACE`): an edit the kept analysis covers is analyzed again from it, and only
//! what cannot be (a changed configuration) is analyzed whole.
//!
//! `lsp_oracle` compares every step of its groups the same way, for the facts each rule reads
//! across files.

mod common;

use common::{Project, heki_command, output, packs};
use std::collections::BTreeSet;
use std::path::Path;

const CONFIG: &str = "[project]
name = \"t\"

[tool.heki.lint]
extend-select = [\"MUT101\", \"MUT111\", \"MUT201\", \"MUT203\", \"MUT204\"]

[[tool.heki.write-owners]]
name = \"config-writes\"
targets = [\"pkg.config.Config.debug\", \"pkg.config.Config.gone\"]
allowed-writers = [\"pkg.setup.load\", \"pkg.setup.main\", \"pkg.setup.audit\", { methods = \"reset\" }]
unused-allowances = \"warning\"
";

const CONFIG_CLASS: &str = "class Config:
    def __init__(self) -> None:
        self.debug = False

    def reset(self) -> None:
        self.debug = False
";

/// `load` and `main` write the guarded attribute where the contract allows them, `patch` does
/// not, and `audit` writes nothing: its entry allows no access.
const SETUP: &str = "from pkg.config import Config


def load(cfg: Config) -> None:
    cfg.debug = True


def main() -> None:
    load(Config())


def patch(cfg: Config) -> None:
    cfg.debug = False


def audit(cfg: Config) -> str:
    return str(cfg.debug)
";

/// The module many others import: one waiting call, one quick helper.
const HUB: &str = "import time


def wait() -> None:
    time.sleep(1)


def quick() -> int:
    return 1
";

fn leaf(i: usize) -> String {
    let call = if i == 0 { "wait()" } else { "quick()" };
    format!(
        "from pkg.hub import quick, wait\n\n\nasync def run_{i}() -> None:\n    {call}\n\n\ndef unused_{i}() -> int:\n    return quick()\n"
    )
}

/// An attribute hook bound after a class body: the run notes the writes it drops.
const MODELS: &str = "from functools import cached_property


class Picked:
    def __init__(self) -> None:
        self.raw: dict[str, object] = {}

    @cached_property
    def features(self) -> int:
        return len(self.raw)

    def load(self, key: str) -> None:
        self.raw[key] = 1
";

const HOOKS: &str = "from pkg.models import Picked


def hook(target):
    target.__delattr__ = object.__delattr__


hook(Picked)
";

const LEAVES: usize = 6;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/config.py", CONFIG_CLASS)
        .write("pkg/setup.py", SETUP)
        .write("pkg/hub.py", HUB)
        .write("pkg/models.py", MODELS)
        .write("pkg/hooks.py", HOOKS)
        // A heuristic report of an exact rule, which a run without `--heuristic` withholds.
        .write(
            "pkg/delays.py",
            "import time\n\n\nasync def handler(delay: float) -> None:\n    time.sleep(delay)\n",
        );
    for i in 0..LEAVES {
        p.write(&format!("pkg/leaf_{i}.py"), &leaf(i));
    }
    p
}

/// What a step does to the project.
enum Edit {
    Write(&'static str, String),
    /// The bytes are the file's now, through the link when the path is one.
    Bytes(&'static str, &'static [u8]),
    Remove(&'static str),
    Rename(&'static str, &'static str),
    /// A symbolic link to the target is at the path now, in the place of its file if it had one.
    #[cfg(unix)]
    Link(&'static str, &'static str),
}

/// The way the cached run takes after a step.
#[derive(Debug, PartialEq, Eq)]
enum Way {
    /// The result of a run of the same files.
    Hit,
    /// The kept analysis, with the files whose rel paths are given analyzed again among others.
    Warm(&'static [&'static str]),
    /// As `Warm`, with no judgment over the whole index: the restored judgments and their
    /// allowance marks hold.
    Unjudged(&'static [&'static str]),
    /// As `Warm`, with no other file analyzed or checked again.
    Only(&'static [&'static str]),
    /// The analysis of the whole project.
    Cold,
}

struct Step {
    name: &'static str,
    edits: Vec<Edit>,
    way: Way,
}

fn step(name: &'static str, edits: Vec<Edit>, way: Way) -> Step {
    Step { name, edits, way }
}

fn write(rel: &'static str, text: impl Into<String>) -> Edit {
    Edit::Write(rel, text.into())
}

fn apply(p: &Project, edit: &Edit) {
    match edit {
        Edit::Write(rel, text) => {
            p.write(rel, text);
        }
        Edit::Bytes(rel, bytes) => {
            let path = p.dir.join(rel);
            let link = path.is_symlink();
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(path.is_symlink(), link, "{rel}");
        }
        Edit::Remove(rel) => std::fs::remove_file(p.dir.join(rel)).unwrap(),
        Edit::Rename(from, to) => std::fs::rename(p.dir.join(from), p.dir.join(to)).unwrap(),
        #[cfg(unix)]
        Edit::Link(rel, target) => {
            _ = std::fs::remove_file(p.dir.join(rel));
            std::os::unix::fs::symlink(target, p.dir.join(rel)).unwrap();
        }
    }
}

/// The number of files the trace says a warm run analyzed again.
fn analyzed_again(way: &str) -> Option<usize> {
    let rest = way.strip_prefix("warm (")?;
    rest.split(' ').next()?.replace(',', "").parse().ok()
}

/// Runs `steps` on `p` with one cache folder, comparing each step's cached run with a run with
/// no cache in the text and the JSON output, and checking the way the cached run took.
fn run_steps(p: &Project, steps: &[Step]) {
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--heuristic", "--fail-on", "warning"];
    let json = [&check[..], &["--output-format", "json"]].concat();
    // Without `--heuristic`, the heuristic reports of exact rules are withheld, and each cached
    // run counts them as the run with no cache does.
    let exact = ["check", "--fail-on", "warning"];
    let (first, way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert!(first.1.contains("EFF101"), "{first:?}");
    p.heki_incrementally(&cache, &exact);
    for step in steps {
        for edit in &step.edits {
            apply(p, edit);
        }
        let (_, way) = p.heki_incrementally(&cache, &check);
        let name = step.name;
        match step.way {
            Way::Hit => assert_eq!(way, "hit", "step `{name}`"),
            Way::Only(files) => {
                let again = analyzed_again(&way);
                assert_eq!(again, Some(files.len()), "step `{name}`: {way}");
            }
            Way::Cold => assert!(way.starts_with("cold"), "step `{name}`: {way}"),
            Way::Warm(files) | Way::Unjudged(files) => {
                let again = analyzed_again(&way);
                assert!(
                    again.is_some_and(|n| n >= files.len()),
                    "step `{name}`: {way}"
                );
                if matches!(step.way, Way::Unjudged(_)) {
                    assert!(way.ends_with(" 0 judgments over the whole index)"), "{way}");
                }
            }
        }
        let (_, way) = p.heki_incrementally(&cache, &exact);
        let expected = if matches!(step.way, Way::Hit) {
            "hit"
        } else {
            ""
        };
        assert!(
            way.starts_with(expected),
            "step `{name}` without --heuristic: {way}"
        );
        // The JSON output of the same files: the result the run before wrote.
        let (_, way) = p.heki_incrementally(&cache, &json);
        assert_eq!(way, "hit", "step `{name}` in JSON");
    }
}

fn steps() -> Vec<Step> {
    let comment = format!("{HUB}# a note at the end\n");
    let comments = format!("{comment}# another note\n");
    let moved = format!("# a note at the top\n\n{HUB}");
    let blocking_quick = HUB.replace(
        "def quick() -> int:\n    return 1",
        "def quick() -> int:\n    time.sleep(1)\n    return 1",
    );
    let declared = format!("{HUB}\n\ndef extra() -> None:\n    time.sleep(1)\n");
    let declared_noted = format!("{declared}# a note at the end\n");
    let leaf_noted =
        format!("# a note\n{}", leaf(0)).replace("    wait()", "    # waits\n    wait()");
    let leaf_declared = format!("{}\n\ndef more() -> None:\n    pass\n", leaf(3));
    let no_audit = SETUP.replace(
        "cfg.debug = False\n\n\ndef audit",
        "cfg.debug = False\n\n\ndef audit_gone",
    );
    let audit_writes = SETUP.replace(
        "    return str(cfg.debug)",
        "    cfg.debug = True\n    return str(cfg.debug)",
    );
    let subclassed = format!("{CONFIG_CLASS}\n\nclass Verbose(Config):\n    pass\n");
    let config_off = CONFIG.replace("unused-allowances = \"warning\"\n", "");
    let explained = |why: &str| {
        CONFIG.replace(
            "\n[[tool.heki.write-owners]]\n",
            &format!("\n[[tool.heki.write-owners]]\nrationale = \"{why}\"\n"),
        )
    };
    let rules = "extend-select = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT206\", \"EFF201\"]";
    let globs = format!(
        "{}\n{GLOB_CONTRACTS}",
        CONFIG.replace(
            "extend-select = [\"MUT101\", \"MUT111\", \"MUT201\", \"MUT203\", \"MUT204\"]",
            rules
        )
    );
    let other = |body: &str| format!("{OTHER}{body}");
    let fill = |body: &str| format!("{FILL}    {body}\n");
    vec![
        step("nothing changed", Vec::new(), Way::Hit),
        step(
            "a comment at the end of the hub",
            vec![write("pkg/hub.py", comment)],
            Way::Warm(&["pkg/hub.py"]),
        ),
        step(
            "another comment at the end of the hub",
            vec![write("pkg/hub.py", comments)],
            Way::Unjudged(&["pkg/hub.py"]),
        ),
        step(
            "a line at the top of the hub moves every line below",
            vec![write("pkg/hub.py", moved.clone())],
            Way::Unjudged(&["pkg/hub.py"]),
        ),
        step(
            "a comment at the top of a leaf",
            vec![write("pkg/leaf_0.py", format!("# a note\n{}", leaf(0)))],
            Way::Unjudged(&["pkg/leaf_0.py"]),
        ),
        step(
            "a comment in the body of the leaf",
            vec![write("pkg/leaf_0.py", leaf_noted)],
            Way::Unjudged(&["pkg/leaf_0.py"]),
        ),
        // The class gets a subclass first, so no judgment is left to move with the hub's lines.
        step(
            "a guarded class gets a subclass while lines of the hub move",
            vec![
                write("pkg/config.py", subclassed.clone()),
                write("pkg/hub.py", format!("# another note\n{moved}")),
            ],
            Way::Warm(&["pkg/config.py", "pkg/hub.py"]),
        ),
        step(
            "the class and the leaf are as they were",
            vec![
                write("pkg/config.py", CONFIG_CLASS),
                write("pkg/leaf_0.py", leaf(0)),
            ],
            Way::Warm(&["pkg/config.py", "pkg/leaf_0.py"]),
        ),
        step(
            "a body of the hub starts waiting",
            vec![write("pkg/hub.py", blocking_quick)],
            Way::Warm(&["pkg/hub.py"]),
        ),
        step(
            "the hub is as it was",
            vec![write("pkg/hub.py", HUB)],
            Way::Warm(&["pkg/hub.py"]),
        ),
        step(
            "a leaf declares a function",
            vec![write("pkg/leaf_3.py", leaf_declared)],
            Way::Warm(&["pkg/leaf_3.py"]),
        ),
        step(
            "the hub declares a function",
            vec![write("pkg/hub.py", declared)],
            Way::Warm(&["pkg/hub.py"]),
        ),
        step(
            "a file is added",
            vec![write(
                "pkg/added.py",
                "from pkg.hub import extra\n\n\nasync def go() -> None:\n    extra()\n",
            )],
            Way::Warm(&["pkg/added.py"]),
        ),
        step(
            "a file is renamed",
            vec![Edit::Rename("pkg/added.py", "pkg/renamed.py")],
            Way::Warm(&["pkg/added.py", "pkg/renamed.py"]),
        ),
        step(
            "a file is removed",
            vec![Edit::Remove("pkg/renamed.py")],
            Way::Warm(&["pkg/renamed.py"]),
        ),
        step(
            "an allowed writer starts writing",
            vec![write("pkg/setup.py", audit_writes)],
            Way::Warm(&["pkg/setup.py"]),
        ),
        step(
            "the allowed writer is gone",
            vec![write("pkg/setup.py", no_audit)],
            Way::Warm(&["pkg/setup.py"]),
        ),
        step(
            "the writers are as they were",
            vec![write("pkg/setup.py", SETUP)],
            Way::Warm(&["pkg/setup.py"]),
        ),
        step(
            "the hook goes",
            vec![write("pkg/hooks.py", "from pkg.models import Picked\n")],
            Way::Warm(&["pkg/hooks.py"]),
        ),
        step(
            "the hook is back",
            vec![write("pkg/hooks.py", HOOKS)],
            Way::Warm(&["pkg/hooks.py"]),
        ),
        step(
            "a module stops parsing",
            vec![write("pkg/leaf_1.py", "def broken(:\n")],
            Way::Warm(&["pkg/leaf_1.py"]),
        ),
        // Every file is checked again when the contracts resolve differently, the module that
        // does not parse among them: its syntax error stays its report.
        step(
            "the guarded class gets a subclass while a module does not parse",
            vec![write("pkg/config.py", subclassed)],
            Way::Warm(&["pkg/config.py"]),
        ),
        step(
            "the guarded class is as it was while a module does not parse",
            vec![write("pkg/config.py", CONFIG_CLASS)],
            Way::Warm(&["pkg/config.py"]),
        ),
        step(
            "a module is not text in its encoding",
            vec![Edit::Bytes(
                "pkg/leaf_2.py",
                b"# -*- coding: cp1252 -*-\nx = 1\n",
            )],
            Way::Warm(&["pkg/leaf_2.py"]),
        ),
        step(
            "the hub changes while a module is not text in its encoding",
            vec![write("pkg/hub.py", declared_noted)],
            Way::Unjudged(&["pkg/hub.py"]),
        ),
        step(
            "both modules are repaired",
            vec![
                write("pkg/leaf_1.py", leaf(1)),
                write("pkg/leaf_2.py", leaf(2)),
            ],
            Way::Warm(&["pkg/leaf_1.py", "pkg/leaf_2.py"]),
        ),
        step(
            "a package marker is added",
            vec![
                write("pkg/sub/__init__.py", ""),
                write("pkg/sub/inner.py", leaf(5)),
            ],
            Way::Warm(&["pkg/sub/__init__.py", "pkg/sub/inner.py"]),
        ),
        step(
            "the configuration changes",
            vec![write("pyproject.toml", config_off)],
            Way::Cold,
        ),
        step(
            "a contract gets a rationale",
            vec![write("pyproject.toml", explained("Each load is logged."))],
            Way::Cold,
        ),
        step(
            "the rationale changes",
            vec![write("pyproject.toml", explained("A load is logged once."))],
            Way::Cold,
        ),
        step(
            "the configuration is as it was, with an edit since its run",
            vec![write("pyproject.toml", CONFIG), write("pkg/hub.py", HUB)],
            Way::Warm(&["pkg/hub.py"]),
        ),
        // What the classes have of the names a glob names on objects of unknown class reaches
        // the files reading such names only when the names of a target change. The names
        // written are names some project class has already. Without `MUT111`, whose stale
        // writes a method's edit may change, nothing else reaches other files.
        step(
            "contracts naming a class's members by globs, reporting what they cannot judge",
            vec![
                write("pyproject.toml", globs),
                write("pkg/store.py", STORE),
                write("pkg/peek.py", PEEK),
                write("pkg/other.py", other("")),
                write("pkg/fill.py", fill("return None")),
            ],
            Way::Cold,
        ),
        step(
            "the writer prints the store",
            vec![write("pkg/fill.py", fill("print(store)"))],
            Way::Warm(&["pkg/fill.py"]),
        ),
        step(
            "a public name written on a store",
            vec![write("pkg/fill.py", fill("store.size = 1"))],
            Way::Only(&["pkg/fill.py"]),
        ),
        // The boundary's glob names one name more, which the scope function reads: every file
        // is checked again.
        step(
            "a private name written on a store",
            vec![write("pkg/fill.py", fill("store._size = 1"))],
            Way::Warm(&["pkg/fill.py"]),
        ),
        step(
            "another class gains the name read on an object of unknown class",
            vec![write("pkg/other.py", other("        self._rows = None\n"))],
            Way::Only(&["pkg/other.py", "pkg/peek.py"]),
        ),
        step(
            "it loses it again",
            vec![write("pkg/other.py", other(""))],
            Way::Only(&["pkg/other.py", "pkg/peek.py"]),
        ),
        // Whether the contracts read an entry two ways is one answer for the project, judged
        // once: a function declared in a module they name reaches only the files reading it.
        step(
            "a module the contracts name declares a function",
            vec![write("pkg/store.py", format!("{STORE}{MAKE}"))],
            Way::Only(&["pkg/store.py", "pkg/fill.py"]),
        ),
        step(
            "the function is gone again",
            vec![write("pkg/store.py", STORE)],
            Way::Only(&["pkg/store.py", "pkg/fill.py"]),
        ),
    ]
}

/// A `read-owners` contract with `unresolved = "unique"` and an effect boundary reporting what
/// it cannot judge, both naming the private members of `Store` by a glob.
const GLOB_CONTRACTS: &str = "[[tool.heki.read-owners]]
name = \"store-reads\"
targets = [\"pkg.store.Store._*\"]
allowed-readers = [\"pkg.store\"]
unresolved = \"unique\"

[[tool.heki.effect-boundaries]]
name = \"peek-pure\"
scopes = [\"pkg.peek\"]
forbid-reads = [\"pkg.store.Store._[!_]*\"]
unresolved = \"report\"
";

const STORE: &str = "class Store:
    def __init__(self) -> None:
        self._rows = 1
";

/// A function declared after `Store`.
const MAKE: &str = "\n\ndef make() -> Store:\n    return Store()\n";

/// Reads on an object of unknown class of a name only `Store` has and of one only `Other` has.
const PEEK: &str = "def peek(store):
    return store._rows, store._size
";

const OTHER: &str = "class Other:
    def __init__(self) -> None:
        self._size = 0
        self.size = 0
";

const FILL: &str = "from pkg.store import Store


def fill(store: Store) -> None:
";

#[test]
fn a_cached_run_after_each_edit_prints_what_a_run_with_no_cache_prints() {
    let p = project("cache_oracle_edits");
    run_steps(&p, &steps());
}

/// The entries a read looks up are kept only while a contract names one: a configuration naming
/// one analyzes the whole project, and the cached run then follows each edit of a reader.
#[test]
fn a_cached_run_follows_the_entries_a_read_looks_up() {
    let p = project("cache_oracle_read_entries");
    let reader = |key: &str| {
        let body = format!("    return picked.raw.get(\"{key}\")\n");
        format!("from pkg.models import Picked\n\n\ndef look(picked: Picked):\n{body}")
    };
    p.write("pkg/look.py", &reader("other"));
    let contract = "\n[[tool.heki.read-owners]]\nname = \"entry\"\ntargets = ['pkg.models.Picked.raw[\"k\"]']\nallowed-readers = [\"pkg.models\"]\n";
    let steps = [
        step(
            "a contract names an entry no code reads",
            vec![write("pyproject.toml", format!("{CONFIG}{contract}"))],
            Way::Cold,
        ),
        step(
            "a function reads it",
            vec![write("pkg/look.py", reader("k"))],
            Way::Warm(&["pkg/look.py"]),
        ),
    ];
    run_steps(&p, &steps);
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    assert!(stdout.contains("look.py"), "{stdout}");
}

/// A class of its own module, a subclass in a second one, and a waiting call through an instance
/// in a third.
const BASE: &str = "class Base:
    def __init__(self) -> None:
        self.rows: dict[str, int] = {}

    def pull(self) -> int:
        return 1
";

const DERIVED: &str = "from pkg.base import Base


class Derived(Base):
    def push(self) -> int:
        return self.pull()
";

const DRIVE: &str = "from pkg.derived import Derived


async def drive() -> int:
    return Derived().push()
";

const WAITING_BASE: &str = "import time


class Base:
    def __init__(self) -> None:
        self.rows: dict[str, int] = {}

    def fetch(self) -> int:
        time.sleep(1)
        return 1
";

/// Edits of several files at once that depend on each other: each file is analyzed against the
/// others as they are after the edit, and what no file of the edit is reads of them is found.
fn steps_together() -> Vec<Step> {
    let fetching = DERIVED.replace("self.pull()", "self.fetch()");
    let own_pull = format!("{DERIVED}\n    def pull(self) -> int:\n        return 2\n");
    let moved = |text: &str| text.replace("pkg.base", "pkg.root");
    let of_config = "from pkg.config import Config\n\n\nclass Quiet(Config):\n    pass\n";
    let writes_quiet =
        "from pkg.quiet import Quiet\n\n\ndef hush(q: Quiet) -> None:\n    q.debug = True\n";
    let free = "class Quiet:\n    def __init__(self) -> None:\n        self.debug = False\n";
    let package_hub = "from pkg.hub.calls import quick, wait\n\n__all__ = [\"quick\", \"wait\"]\n";
    let stub = "def quick() -> int: ...\ndef wait() -> None: ...\n";
    vec![
        step(
            "a class, its subclass, and their user appear",
            vec![
                write("pkg/base.py", BASE),
                write("pkg/derived.py", DERIVED),
                write("pkg/drive.py", DRIVE),
            ],
            Way::Warm(&["pkg/base.py", "pkg/derived.py", "pkg/drive.py"]),
        ),
        step(
            "the base renames a method, which waits now, and the subclass calls it",
            vec![
                write("pkg/base.py", WAITING_BASE),
                write("pkg/derived.py", fetching.clone()),
            ],
            Way::Warm(&["pkg/base.py", "pkg/derived.py", "pkg/drive.py"]),
        ),
        step(
            "the base loses the method the subclass now defines",
            vec![
                write("pkg/base.py", BASE.replace("def pull", "def peek")),
                write("pkg/derived.py", own_pull),
            ],
            Way::Warm(&["pkg/base.py", "pkg/derived.py", "pkg/drive.py"]),
        ),
        step(
            "the module of the base is renamed with its importer, and waits",
            vec![
                Edit::Remove("pkg/base.py"),
                write("pkg/root.py", WAITING_BASE),
                write("pkg/derived.py", moved(&fetching)),
            ],
            Way::Warm(&[
                "pkg/base.py",
                "pkg/root.py",
                "pkg/derived.py",
                "pkg/drive.py",
            ]),
        ),
        step(
            "two modules swap their texts",
            vec![
                write("pkg/root.py", moved(&fetching)),
                write("pkg/derived.py", WAITING_BASE),
            ],
            Way::Warm(&["pkg/root.py", "pkg/derived.py", "pkg/drive.py"]),
        ),
        step(
            "they swap them back, and the subclass does not parse",
            vec![
                write("pkg/root.py", WAITING_BASE),
                write("pkg/derived.py", "class Derived(:\n"),
            ],
            Way::Warm(&["pkg/root.py", "pkg/derived.py", "pkg/drive.py"]),
        ),
        step(
            "the subclass is repaired while its base no longer waits",
            vec![
                write("pkg/root.py", BASE),
                write("pkg/derived.py", moved(DERIVED)),
            ],
            Way::Warm(&["pkg/root.py", "pkg/derived.py", "pkg/drive.py"]),
        ),
        step(
            "a guarded class gets a subclass that another module writes",
            vec![
                write("pkg/quiet.py", of_config),
                write("pkg/hush.py", writes_quiet),
            ],
            Way::Warm(&["pkg/quiet.py", "pkg/hush.py"]),
        ),
        step(
            "the class derives from it no longer, while the guarded class loses the attribute",
            vec![
                write("pkg/quiet.py", free),
                write("pkg/config.py", CONFIG_CLASS.replace("debug", "gone")),
            ],
            Way::Warm(&["pkg/quiet.py", "pkg/config.py", "pkg/hush.py"]),
        ),
        step(
            "both are as they were",
            vec![
                write("pkg/quiet.py", of_config),
                write("pkg/config.py", CONFIG_CLASS),
            ],
            Way::Warm(&["pkg/quiet.py", "pkg/config.py", "pkg/hush.py"]),
        ),
        step(
            "a module becomes the package of its name",
            vec![
                Edit::Remove("pkg/hub.py"),
                write("pkg/hub/__init__.py", package_hub),
                write("pkg/hub/calls.py", HUB),
            ],
            Way::Warm(&["pkg/hub.py", "pkg/hub/__init__.py", "pkg/hub/calls.py"]),
        ),
        step(
            "the package becomes a module that waits elsewhere, beside a stub",
            vec![
                Edit::Remove("pkg/hub/__init__.py"),
                Edit::Remove("pkg/hub/calls.py"),
                write(
                    "pkg/hub.py",
                    HUB.replace("time.sleep(1)", "pass")
                        .replace("return 1", "time.sleep(1)\n    return 1"),
                ),
                write("pkg/hub.pyi", stub),
            ],
            Way::Warm(&["pkg/hub.py", "pkg/hub/__init__.py", "pkg/hub/calls.py"]),
        ),
        step(
            "the stub stays without the module while a leaf changes",
            vec![Edit::Remove("pkg/hub.py"), write("pkg/leaf_1.py", leaf(0))],
            Way::Warm(&["pkg/hub.py", "pkg/leaf_1.py"]),
        ),
        step(
            "the module is back and the stub gone",
            vec![write("pkg/hub.py", HUB), Edit::Remove("pkg/hub.pyi")],
            Way::Warm(&["pkg/hub.py", "pkg/hub.pyi", "pkg/leaf_1.py"]),
        ),
        step(
            "lines of three files move and nothing else",
            vec![
                write("pkg/hub.py", format!("# a note\n{HUB}")),
                write("pkg/setup.py", format!("# a note\n{SETUP}")),
                write("pkg/leaf_0.py", format!("# a note\n{}", leaf(0))),
            ],
            Way::Warm(&["pkg/hub.py", "pkg/setup.py", "pkg/leaf_0.py"]),
        ),
        step(
            "lines of the same files move again",
            vec![
                write("pkg/hub.py", format!("# a note\n\n{HUB}")),
                write("pkg/setup.py", SETUP),
                write("pkg/leaf_0.py", leaf(0)),
            ],
            Way::Unjudged(&["pkg/hub.py", "pkg/setup.py", "pkg/leaf_0.py"]),
        ),
    ]
}

/// What several files of one edit change of each other is seen, whichever of them comes first.
#[test]
fn a_cached_run_after_files_changed_together_prints_what_a_run_with_no_cache_prints() {
    let p = project("cache_oracle_together");
    run_steps(&p, &steps_together());
}

/// An attribute that holds what the attributes of two other modules hold is judged again when
/// the first declares another class, and when a module that reads neither stores into the second.
#[test]
fn an_attribute_read_into_another_is_judged_again() {
    let holder = "import time\n\n\nclass Client:\n    def fetch(self) -> int:\n        time.sleep(1)\n        return 1\n\n\nclass Quiet:\n    def fetch(self) -> int:\n        return 1\n\n\nclass Holder:\n    client: Client\n";
    let middle = "from pkg.holder import Holder\n\n\nclass Middle:\n    def __init__(self, holder: Holder) -> None:\n        self.client = holder.client\n";
    let user = "from pkg.middle import Middle\n\n\nclass Use:\n    def __init__(self, middle: Middle) -> None:\n        self.client = middle.client\n\n    async def run(self) -> int:\n        return self.client.fetch()\n";
    let patch = "from pkg.holder import Quiet\nfrom pkg.middle import Middle\n\n\ndef patch(middle: Middle) -> None:\n    middle.client = Quiet()\n";
    let p = project("cache_oracle_read_into");
    p.write("pkg/holder.py", holder)
        .write("pkg/middle.py", middle)
        .write("pkg/use.py", user);
    run_steps(
        &p,
        &[
            step(
                "the first attribute is declared of another class",
                vec![write(
                    "pkg/holder.py",
                    holder.replace("client: Client", "client: Quiet"),
                )],
                Way::Warm(&["pkg/holder.py", "pkg/use.py"]),
            ),
            step(
                "it is declared of the first class again",
                vec![write("pkg/holder.py", holder)],
                Way::Warm(&["pkg/holder.py", "pkg/use.py"]),
            ),
            step(
                "a module stores into the second attribute",
                vec![write("pkg/patch.py", patch)],
                Way::Warm(&["pkg/patch.py", "pkg/use.py"]),
            ),
            step(
                "the module is gone",
                vec![Edit::Remove("pkg/patch.py")],
                Way::Warm(&["pkg/patch.py", "pkg/use.py"]),
            ),
        ],
    );
}

/// The functions of two files that define one module have the same keys, and at equal places one
/// report may stand for both. Lines that move in both files, and then in one of them and in a file
/// of another module, leave each file with the reports a run with no cache gives it.
#[test]
fn files_of_one_module_that_moved_together_are_judged_again() {
    let model = "class Field:\n    def __init__(self) -> None:\n        self._cache: dict = {}\n\n\ndef reset(field: Field) -> None:\n    field._cache = {}\n";
    let user = "from pkg.model import Field\n\n\ndef empty(field: Field) -> None:\n    field._cache = {}\n";
    let p = Project::new("cache_oracle_one_module");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\nname = \"caches\"\ntargets = [\"pkg.model.Field._cache\"]\nallowed-writers = [\"pkg.store\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", model)
    .write("pkg/model/__init__.py", model)
    .write("pkg/user.py", user);
    let cache = p.dir.join(".heki_cache");
    let reported = || {
        let ((_, out, _), way) = p.heki_incrementally(&cache, &["check", "--heuristic"]);
        let places = ["pkg/model.py", "pkg/model/__init__.py", "pkg/user.py"];
        (places.map(|path| out.contains(&format!("{path}:"))), way)
    };
    let (_, way) = reported();
    assert!(way.starts_with("cold"), "{way}");
    let moved =
        |text: &str, note: &str| text.replace("    field.", &format!("    # {note}\n    field."));
    let edits = [
        ["pkg/model.py", "pkg/model/__init__.py"],
        ["pkg/model/__init__.py", "pkg/user.py"],
    ];
    for (note, paths) in ["one", "two\n    # lines"].into_iter().zip(edits) {
        for path in paths {
            let text = if path == "pkg/user.py" { user } else { model };
            p.write(path, &moved(text, note));
        }
        let (_, way) = reported();
        assert!(way.starts_with("warm"), "{way}");
    }
    let (found, _) = reported();
    assert_eq!(found, [true; 3]);
}

/// Two files that define one module, with one text and with two: a report on a function both have
/// is in one of them, in a run from nothing too, which checks files by themselves. When that file
/// or the other is deleted, the report is in the one that is left.
#[test]
fn a_file_keeps_its_reports_when_another_of_its_module_is_deleted() {
    let queue = "class Queue:\n    def __init__(self) -> None:\n        self.items: dict[str, int] = {}\n        self.kept = self._cycle()\n\n    def _cycle(self):\n        for item in self.items:\n            yield item\n\n    def drop(self, item: str) -> None:\n        del self.items[item]\n";
    let popping = queue.replace("del self.items[item]", "self.items.pop(item)");
    let files = ["a/main.py", "b/main.py"];
    for (text, deleted) in [queue, &popping]
        .into_iter()
        .flat_map(|t| files.map(|f| (t, f)))
    {
        let p = Project::new("cache_oracle_module_twice");
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"a\", \"b\"]\n\n[tool.heki.lint]\nextend-select = [\"MUT113\"]\n",
        )
        .write(files[0], queue)
        .write(files[1], text);
        let cache = p.dir.join(".heki_cache");
        let reported = || {
            let ((_, out, _), way) = p.heki_incrementally(&cache, &["check", "--heuristic"]);
            (files.map(|file| out.contains(&format!("{file}:7:"))), way)
        };
        let (found, way) = reported();
        assert!(way.starts_with("cold"), "{way}");
        assert_ne!(found, [false; 2]);
        std::fs::remove_file(p.dir.join(deleted)).unwrap();
        let (found, way) = reported();
        assert!(way.starts_with("warm"), "{way}");
        assert_eq!(
            found,
            files.map(|file| file != deleted),
            "without {deleted}"
        );
    }
}

/// A class of a new file derives from two library classes no class named before, and so passes a
/// test in a file that names none of them: that file is checked again.
#[test]
fn a_test_of_a_library_class_is_judged_again_for_a_class_of_a_new_file() {
    let api = "import time\nfrom threading import Thread\n\n\nclass Api(Thread):\n    def fetch(self):\n        time.sleep(1)\n\n\nasync def run(x: Exception | Api):\n    if isinstance(x, Thread):\n        x.fetch()\n";
    let pool = "from threading import Timer\n\n\nclass Pool(Timer, OSError):\n    def fetch(self):\n        return 1\n";
    let p = Project::new("cache_oracle_library_bases");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF101\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/api.py", api);
    let cache = p.dir.join(".heki_cache");
    let reported = || {
        let ((_, out, _), way) = p.heki_incrementally(&cache, &["check", "--heuristic"]);
        assert!(out.contains("pkg/api.py:12:"), "{out}");
        (out.contains("[warning, heuristic]"), way)
    };
    let (heuristic, way) = reported();
    assert!(!heuristic && way.starts_with("cold"), "{way}");
    p.write("pkg/pool.py", pool);
    let (heuristic, way) = reported();
    assert!(heuristic && way.starts_with("warm"), "{way}");
    std::fs::remove_file(p.dir.join("pkg/pool.py")).unwrap();
    assert!(!reported().0);
}

/// The same edits with the analysis on one thread: the order a refresh re-analyzes files in
/// does not show in the output.
#[test]
fn a_cached_run_on_one_thread_prints_what_a_run_with_no_cache_prints() {
    let p = project("cache_oracle_one_thread");
    let cache = p.dir.join(".heki_cache");
    let run = |cached: bool| {
        let mut command = heki_command();
        command
            .args(["check", "--heuristic", "--fail-on", "warning"])
            .current_dir(&p.dir)
            .env("RAYON_NUM_THREADS", "1");
        if cached {
            command
                .env_remove("HEKI_NO_CACHE")
                .env("HEKI_CACHE_DIR", &cache)
                .env("HEKI_CACHE_REFRESH_LIMIT", "none");
        }
        output(&mut command)
    };
    run(true);
    for (rel, text) in [
        (
            "pkg/hub.py",
            format!("{HUB}\n\ndef extra() -> None:\n    time.sleep(1)\n"),
        ),
        ("pkg/leaf_4.py", leaf(0)),
        ("pkg/hub.py", HUB.to_owned()),
    ] {
        p.write(rel, &text);
        assert_eq!(run(true), run(false), "{rel}");
    }
}

/// A file that becomes a link is the module of the file it leads to, and the module it was is
/// gone with its classes, also when both hold the same text or the other does not parse.
/// Discovery finds the other by the link alone, since it is in a hidden folder.
#[cfg(unix)]
#[test]
fn a_file_replaced_by_a_link_is_no_longer_the_module_it_was() {
    let config = "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"saves\"\ntargets = [\"**.Store.save\"]\nallowed-callers = [\"owner\"]\n";
    let store =
        "import time\n\n\nclass Store:\n    def save(self) -> None:\n        time.sleep(1)\n";
    let user = "from pkg.store import Store\n\n\nasync def save(store: Store) -> None:\n    store.save()\n";
    let p = Project::new("cache_oracle_link");
    p.write("pyproject.toml", config)
        .write("pkg/__init__.py", "")
        .write("pkg/store.py", store)
        .write("pkg/user.py", user)
        .write(".shared/store.py", store)
        .write(".shared/broken.py", "def (:\n");
    let path = "pkg/store.py";
    let file_again = || vec![Edit::Remove(path), write(path, store)];
    let read = &["pkg/store.py", "pkg/user.py"];
    run_steps(
        &p,
        &[
            step(
                "the class is behind a link to a file with its text",
                vec![Edit::Link(path, "../.shared/store.py")],
                Way::Warm(read),
            ),
            step("its file is there again", file_again(), Way::Warm(read)),
            step(
                "the file is a link to one that does not parse",
                vec![Edit::Link(path, "../.shared/broken.py")],
                Way::Warm(read),
            ),
            step("its file is there once more", file_again(), Way::Warm(read)),
        ],
    );
}

/// Modules that links replace together are gone in one step: what reads the whole index is judged
/// once, however many there are.
#[cfg(unix)]
#[test]
fn modules_replaced_by_links_together_are_judged_once() {
    let store = |n: usize| format!("class Store{n}:\n    def save(self) -> None:\n        pass\n");
    let user = |n: usize| {
        format!(
            "from pkg.store{n} import Store{n}\n\n\ndef save{n}(store: Store{n}) -> None:\n    store.save()\n"
        )
    };
    let p = Project::new("cache_oracle_links_together");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"saves\"\ntargets = [\"**.save\"]\nallowed-callers = [\"owner\"]\n",
    )
    .write("pkg/__init__.py", "");
    for n in 0..10 {
        p.write(&format!("pkg/store{n}.py"), &store(n))
            .write(&format!("pkg/user{n}.py"), &user(n))
            .write(&format!(".shared/store{n}.py"), &store(n));
    }
    let cache = p.dir.join(".heki_cache");
    let ((_, out, _), way) = p.heki_incrementally(&cache, &["check", "--heuristic"]);
    assert!(way.starts_with("cold"), "{way}");
    assert_eq!(out.matches("MUT204").count(), 10, "{out}");
    for n in 0..10 {
        let path = p.dir.join(format!("pkg/store{n}.py"));
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(format!("../.shared/store{n}.py"), &path).unwrap();
    }
    let ((_, out, _), way) = p.heki_incrementally(&cache, &["check", "--heuristic"]);
    assert!(way.ends_with(", 1 judgment over the whole index)"), "{way}");
    assert_eq!(out.matches("MUT204").count(), 0, "{out}");
}

/// A link to a file of the project is that file: when another file with the same text becomes the
/// link, and when an edit goes through it, the callers of the file are judged by its text.
#[cfg(unix)]
#[test]
fn an_edit_reaches_the_callers_of_a_file_that_links_lead_to() {
    let returning = "def wait() -> None:\n    pass\n";
    let sleeping = "import time\n\n\ndef wait() -> None:\n    time.sleep(1)\n";
    let shapes = [
        ("pkg/first.py", "pkg/second.py", "first.py", "pkg.first"),
        ("helper.py", "sub/helper.py", "../helper.py", "helper"),
    ];
    for (n, (file, link, target, module)) in shapes.into_iter().enumerate() {
        let caller =
            format!("from {module} import wait\n\n\nasync def run() -> None:\n    wait()\n");
        let p = Project::new(&format!("cache_oracle_linked_{n}"));
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write(file, sleeping)
            .write(link, sleeping)
            .write("caller.py", &caller);
        run_steps(
            &p,
            &[
                step(
                    "the other file is a link to it",
                    vec![Edit::Link(link, target)],
                    Way::Warm(&[]),
                ),
                step(
                    "an edit of the file",
                    vec![write(file, returning)],
                    Way::Warm(&["caller.py"]),
                ),
                step(
                    "an edit through the link",
                    vec![Edit::Bytes(link, sleeping.as_bytes())],
                    Way::Warm(&["caller.py"]),
                ),
                step(
                    "an edit through a new link that leaves the file broken",
                    vec![
                        Edit::Link("zlink.py", file),
                        Edit::Bytes("zlink.py", b"def (:\n"),
                    ],
                    Way::Warm(&["caller.py"]),
                ),
                step(
                    "the link is a file of its own again",
                    vec![Edit::Remove(link), write(link, returning)],
                    Way::Warm(&[]),
                ),
            ],
        );
    }
}

/// Under a contract that follows the imports of the project, the check of each file reads what
/// resolving all of them reads. What a run keeps of the reads grows with the names all the same,
/// not with the files times the names, which would pass the size the cache may have. The
/// compression of the cache folds the lists of the files as long as one is short, so the larger
/// project has more names than that.
#[test]
fn the_kept_reads_of_an_import_contract_grow_with_the_names() {
    let kept = |files: usize| {
        let p = Project::new(&format!("cache_oracle_reads_{files}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"loaded\"\nreach = \"import-time\"\nforbid-imports = [\"ctypes\"]\n",
        )
        .write("pkg/__init__.py", "");
        let module = |i: usize| {
            let next = (i + 1) % files;
            let taken: String = (0..300).map(|k| format!("    V{next}_{k},\n")).collect();
            let own: String = (0..300).map(|k| format!("V{i}_{k} = {k}\n")).collect();
            format!("from pkg.m{next} import (\n{taken})\n\n{own}")
        };
        for i in 0..files {
            p.write(&format!("pkg/m{i}.py"), &module(i));
        }
        let cache = p.dir.join(".heki_cache");
        let (_, way) = p.heki_incrementally(&cache, &["check"]);
        assert!(way.starts_with("cold"), "{way}");
        // The checks of the first run after it are the first whose reads are recorded. The run
        // after that takes them back and keeps them again.
        for i in 0..2 {
            p.write(&format!("pkg/m{i}.py"), &format!("{}ONE = 1\n", module(i)));
            let (_, way) = p.heki_incrementally(&cache, &["check"]);
            assert!(way.starts_with("warm"), "{way}");
        }
        largest_file(&cache)
    };
    let (small, large) = (kept(10), kept(40));
    assert!(
        large <= small * 8,
        "{small} bytes for 10 files, {large} for 40"
    );
}

/// The size of the largest file under `folder`.
fn largest_file(folder: &Path) -> u64 {
    (std::fs::read_dir(folder).unwrap())
        .map(|entry| {
            let entry = entry.unwrap();
            match entry.file_type().unwrap().is_dir() {
                true => largest_file(&entry.path()),
                false => entry.metadata().unwrap().len(),
            }
        })
        .max()
        .unwrap_or(0)
}

/// A warm run stops analyzing again past its limit and analyzes the whole project: the output
/// is the same. A new declaration in a module other files read is seen before the kept
/// analysis is restored, and more changed files than the limit before they are parsed.
#[test]
fn a_change_reaching_more_files_than_the_limit_analyzes_the_whole_project() {
    let p = project("cache_oracle_limit");
    let cache = p.dir.join(".heki_cache");
    let run = |limit: &str| {
        output(
            heki_command()
                .args(["check", "--heuristic", "--fail-on", "warning"])
                .current_dir(&p.dir)
                .env_remove("HEKI_NO_CACHE")
                .env("HEKI_CACHE_DIR", &cache)
                .env("HEKI_CACHE_TRACE", "1")
                .env("HEKI_TIMING", "1")
                .env("HEKI_CACHE_REFRESH_LIMIT", limit),
        )
    };
    run("none");
    p.write(
        "pkg/hub.py",
        &format!("{HUB}\n\ndef extra() -> None:\n    pass\n"),
    );
    let (code, out, err) = run("1");
    assert!(
        err.contains("heki cache: cold (the change reaches too many files)"),
        "{err}"
    );
    assert!(!err.contains("restore"), "{err}");
    let err: String = (err.split_inclusive('\n'))
        .filter(|l| !l.starts_with("heki cache: ") && !l.starts_with("heki timing: "))
        .collect();
    let cold = output(
        heki_command()
            .args(["check", "--heuristic", "--fail-on", "warning"])
            .current_dir(&p.dir),
    );
    assert_eq!((code, out, err), cold);
    assert!(!packs(&cache).is_empty());
    // More changed files than the limit: the run decides before it parses them.
    for i in [1, 2] {
        p.write(
            &format!("pkg/leaf_{i}.py"),
            &format!("{}# a note\n", leaf(i)),
        );
    }
    let (_, _, err) = run("1");
    assert!(
        err.contains("heki cache: cold (the change reaches too many files)"),
        "{err}"
    );
}

/// A directory without its `__init__.py` is a namespace package while a data file is left in it
/// (`IMP107`): no Python file changes when that file comes or goes.
#[test]
fn a_cached_run_sees_the_last_data_file_of_a_gone_package_come_and_go() {
    let p = project("cache_oracle_data_directory");
    p.write(
        "pyproject.toml",
        &CONFIG
            .replace("name = \"t\"", "name = \"pkg\"")
            .replace("\"MUT204\"]", "\"MUT204\", \"IMP107\"]"),
    )
    .write("pkg/data/__init__.py", "")
    .write("pkg/data/words.csv", "");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let csv = "pkg/data/words.csv";
    run_steps(
        &p,
        &[
            step(
                "the package keeps its data file",
                vec![Edit::Remove("pkg/data/__init__.py")],
                Way::Cold,
            ),
            // The settings are those of the first run again.
            step(
                "the data file goes",
                vec![Edit::Remove(csv)],
                Way::Warm(&[]),
            ),
            step("the data file is back", vec![write(csv, "")], Way::Hit),
            step(
                "the data file goes again",
                vec![Edit::Remove(csv)],
                Way::Hit,
            ),
        ],
    );
    let gone = "the public module `pkg.data`, which the summary snapshot records, is gone";
    let check = |p: &Project| p.heki(&["check"]).1;
    assert!(check(&p).contains(gone));
    p.write(csv, "");
    assert!(!check(&p).contains("IMP107"));
}

/// A refresh that reaches more files than the kept analysis foresaw stops at the limit, and the
/// run analyzes the whole project: a function that one module calls returns another class, which
/// the attribute two other modules read from that module then holds.
#[test]
fn a_refresh_past_the_limit_analyzes_the_whole_project() {
    const KINDS: &str = "class One:
    def run(self) -> int:
        return 1


class Two:
    def run(self) -> int:
        return 2
";
    const MAKER: &str = "from pkg.kinds import One, Two


def make() -> One:
    return One()
";
    const HOLDER: &str = "from pkg.maker import make


class Holder:
    def __init__(self) -> None:
        self.held = make()
";
    let p = project("cache_oracle_refresh_limit");
    p.write("pkg/kinds.py", KINDS);
    p.write("pkg/maker.py", MAKER);
    p.write("pkg/holder.py", HOLDER);
    for user in ["pkg/first_user.py", "pkg/second_user.py"] {
        p.write(
            user,
            "from pkg.holder import Holder\n\n\ndef use(holder: Holder) -> int:\n    return holder.held.run()\n",
        );
    }
    let cache = p.dir.join(".heki_cache");
    let run = |limit: &str| {
        output(
            heki_command()
                .args(["check", "--heuristic", "--fail-on", "warning"])
                .current_dir(&p.dir)
                .env_remove("HEKI_NO_CACHE")
                .env("HEKI_CACHE_DIR", &cache)
                .env("HEKI_CACHE_TRACE", "1")
                .env("HEKI_TIMING", "1")
                .env("HEKI_CACHE_REFRESH_LIMIT", limit),
        )
    };
    run("none");
    let of_two = MAKER
        .replace("-> One", "-> Two")
        .replace("return One", "return Two");
    p.write("pkg/maker.py", &of_two);
    let (code, out, err) = run("3");
    assert!(
        err.contains("heki cache: cold (the change reaches too many files)"),
        "{err}"
    );
    assert!(err.contains("restore"), "{err}");
    let err: String = (err.split_inclusive('\n'))
        .filter(|l| !l.starts_with("heki cache: ") && !l.starts_with("heki timing: "))
        .collect();
    let cold = output(
        heki_command()
            .args(["check", "--heuristic", "--fail-on", "warning"])
            .current_dir(&p.dir),
    );
    assert_eq!((code, out, err), cold);
}

/// An edit can make a rule option name nothing: the lambdas a contract selects take parameters
/// of a pattern no class of their module matches any more. The check that reads the option fails
/// in the refresh, and the run analyzes the whole project, which reports the error.
#[test]
fn a_check_failing_on_a_rule_option_analyzes_the_whole_project() {
    const TABLES: &str = "class LocalParser:
    config = 1
    results: list[int] = []


def gate(name, check):
    return check


GATES = (gate(\"a\", lambda self: bool(self.results)),)
";
    let p = Project::new("cache_oracle_rule_option");
    p.write(
        "pyproject.toml",
        "[project]
name = \"t\"

[tool.heki.lint]
select = [\"EFF201\"]

[[tool.heki.effect-boundaries]]
name = \"gate\"
scopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]
forbid-reads = [\"pkg.tables.LocalParser.*\"]
allow-reads = [\"pkg.tables.LocalParser.config\"]

[[tool.heki.lambda-parameters]]
passed-to = \"pkg.tables.gate\"
parameter = \"check\"
classes = [\"pkg.tables.Local*\"]
",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/tables.py", TABLES);
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--heuristic", "--fail-on", "warning"];
    let ((code, out, _), way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert_eq!(code, 1, "{out}");
    p.write(
        "pkg/tables.py",
        &TABLES.replace("LocalParser", "OtherParser"),
    );
    let ((code, _, err), way) = p.heki_incrementally(&cache, &check);
    assert_eq!(way, "cold (a check failed on the rule options)");
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("names no class in `pkg.tables`"), "{err}");
    p.write("pkg/tables.py", TABLES);
    let (_, way) = p.heki_incrementally(&cache, &check);
    assert_eq!(way, "hit");
}

/// A comment turned into blank lines of its length moves the lines below it while every byte
/// offset stays. The report of another file that shows one of those lines (where `EFF112`'s set
/// takes its order) shows where the line is now in a cached run, as in a run with no cache.
#[test]
fn a_cached_run_shows_a_line_of_another_file_that_moved_without_a_byte_moving() {
    const SOURCE: &str = "# builders
def table(d: dict[str, int]) -> dict[str, int]:
    return {k: d[k] for k in set(d)}
";
    const USE: &str = "import json
from pathlib import Path

from pkg.order_src import table


def save(d: dict[str, int], path: Path) -> None:
    path.write_text(json.dumps(table(d)))
";
    let p = Project::new("cache_oracle_moved_line");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF112\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/order_src.py", SOURCE)
    .write("pkg/order_use.py", USE);
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--heuristic"];
    let ((_, out, _), way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert!(out.contains("pkg/order_src.py:3:"), "{out}");
    let blank = SOURCE.replace("# builders\n", &"\n".repeat(11));
    assert_eq!(blank.len(), SOURCE.len());
    p.write("pkg/order_src.py", &blank);
    let ((_, out, _), way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("warm"), "{way}");
    assert!(out.contains("pkg/order_src.py:13:"), "{out}");
}

const RING_A: &str = "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
const RING_B: &str = "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n";

/// A failing circular import of a run without a selection comes and goes with edits of the other
/// module of the cycle, and turns exact or heuristic with the name of the project, which changes
/// the configuration. Its report is judged once for the state: an edit elsewhere checks the edited
/// file alone.
#[test]
fn a_cached_run_follows_the_circular_imports_of_the_default_rules() {
    let p = Project::new("cache_oracle_circular");
    p.write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/a.py", RING_A)
        .write("pkg/b.py", RING_B)
        .write(
            "pkg/user.py",
            "from pkg.leaf import one\n\n\ndef use():\n    return one()\n",
        )
        .write("pkg/leaf.py", "def one():\n    return 1\n");
    let cache = p.dir.join(".heki_cache");
    let checks = [&["check"][..], &["check", "--heuristic"]];
    let run = |reported: bool| -> [String; 2] {
        checks.map(|args| {
            let ((code, out, _), way) = p.heki_incrementally(&cache, args);
            assert_eq!(code, i32::from(reported), "{out}");
            assert_eq!(out.contains("pkg/b.py:5:19: IMP102"), reported, "{out}");
            way
        })
    };
    assert!(run(true).iter().all(|way| way.starts_with("cold")));
    p.write("pkg/leaf.py", "def one():\n    two = 2\n    return 1\n");
    for way in run(true) {
        assert!(way.starts_with("warm (1 file analyzed again"), "{way}");
    }
    let bound_first = "def helper_a():\n    return 1\n\n\nfrom pkg.b import helper_b\n";
    for (text, reported) in [(bound_first, false), (RING_A, true)] {
        p.write("pkg/a.py", text);
        for way in run(reported) {
            assert!(way.starts_with("warm ("), "{way}");
        }
    }
    p.write("pyproject.toml", "[project]\nname = \"other\"\n");
    let ((code, out, err), _) = p.heki_incrementally(&cache, checks[0]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert!(err.contains("Not shown: 1 heuristic report(s)"), "{err}");
    p.write("pkg/leaf.py", "def one():\n    return 1\n");
    let ((_, out, _), way) = p.heki_incrementally(&cache, checks[1]);
    assert!(out.contains("pkg/b.py:5:19: IMP102"), "{out}{way}");
    p.write("pkg/leaf.py", "def one():\n    three = 3\n    return 1\n");
    let (_, way) = p.heki_incrementally(&cache, checks[1]);
    assert!(way.starts_with("warm (1 file analyzed again"), "{way}");
    // A new signature moves the declarations, so the failures are judged again: the same report,
    // which the cache keeps without the record of its open premises.
    p.write("pkg/other.py", "def two(value):\n    return value\n");
    p.heki_incrementally(&cache, checks[1]);
    p.write("pkg/other.py", "def two(number):\n    return number\n");
    let (_, way) = p.heki_incrementally(&cache, checks[1]);
    let alone = "warm (1 file analyzed again, 1 judgment over the whole index)";
    assert_eq!(way, alone);
}

/// A failing circular import turns heuristic when a file of another source root gets the name of
/// one of its modules, whether heki takes it for the module or not, and exact when it goes.
#[test]
fn a_cached_run_follows_a_module_name_of_two_source_roots() {
    const APP: &str = "from work import go\n\nX = 1\n";
    let p = Project::new("cache_oracle_two_source_roots");
    p.write("pyproject.toml", "[tool.heki]\nsrc = [\"a\", \"b\"]\n")
        .write("a/app.py", APP)
        .write(
            "b/work.py",
            "from app import X\n\n\ndef go() -> None:\n    print(X)\n",
        );
    let cache = p.dir.join(".heki_cache");
    let run = |exact: bool, app: &str| {
        let ((code, out, _), _) = p.heki_incrementally(&cache, &["check"]);
        assert_eq!(
            (code, out.matches("IMP102").count()),
            if exact { (1, 2) } else { (0, 0) }
        );
        let ((_, out, _), way) = p.heki_incrementally(&cache, &["check", "--heuristic"]);
        for path in [app, "b/work.py"] {
            assert!(out.contains(&format!("{path}:1:")), "{out}");
        }
        way
    };
    assert!(run(true, "a/app.py").starts_with("cold"));
    for (second, text, app) in [
        ("a/work.py", "def go() -> None: ...\n", "a/app.py"),
        ("b/app.py", APP, "b/app.py"),
    ] {
        p.write(second, text);
        assert!(run(false, app).starts_with("warm ("));
        std::fs::remove_file(p.dir.join(second)).unwrap();
        assert!(run(true, "a/app.py").starts_with("warm ("));
    }
}

/// A connection whose `restart` and `retry` call each other: each drops the socket only through
/// one of its calls, and `make` returns the result of a call (`MUT112`'s facts). The facts hold
/// the places of those calls.
const MOVES_CONN: &str = "import time


class Conn:
    def __init__(self) -> None:
        self.sock: object | None = None

    def connect(self) -> object:
        if self.sock is None:
            time.sleep(1)
            self.sock = object()
        return self.sock

    def close(self) -> None:
        self.sock = None

    def restart(self, n: int) -> None:
        self.close()
        if n:
            self.retry(n - 1)

    def retry(self, n: int) -> None:
        self.restart(n)
        self.connect()


def make() -> list[int]:
    return build()


def build() -> list[int]:
    return [1]
";

/// An `async def` whose blocking call is a chain through the connection's module, and a function
/// keeping the result of `make`.
const MOVES_USER: &str = "from pkg.conn import Conn, make


async def run(c: Conn) -> None:
    c.restart(2)


def keep(items: list[int]) -> list[int]:
    got = make()
    got.append(len(items))
    return got
";

/// Declarations that hold places: a property with its setter (a name the class body binds
/// twice), a construction through `__new__` (`MUT121` names its line), and a special method
/// bound after the class body (the run's note names its place).
const MOVES_MODELS: &str = "from functools import cached_property


class Picked:
    def __init__(self) -> None:
        self.raw: dict[str, object] = {}
        self.name = \"\"

    @property
    def size(self) -> int:
        return len(self.raw)

    @size.setter
    def size(self, value: int) -> None:
        self.raw[\"size\"] = value

    @cached_property
    def features(self) -> int:
        return len(self.raw)

    def label(self) -> str:
        return self.name


def blank() -> Picked:
    p = Picked.__new__(Picked)
    return p


Picked.__delattr__ = object.__delattr__
";

const MOVES_READER: &str = "from pkg.models import Picked, blank


def fill(p: Picked) -> None:
    p.raw[\"a\"] = 1
    p.size = 2


def show() -> str:
    return blank().label()
";

/// Edits that only move code: a line above a module, a statement in a function that changes no
/// fact. The edited file's facts and declarations are the ones the kept analysis holds but for
/// where they are in its text, so a cached run analyzes that file alone and judges nothing over
/// the whole index again, and prints what a run with no cache prints: the reports of other files
/// show the moved places where they are now. The modules hold the facts whose places counted as
/// changes before: drops made through one call in a call cycle, the calls whose results a
/// function returns, a name a class body binds twice, a construction through `__new__`, and a
/// special method bound after a class body.
#[test]
fn a_cached_run_after_an_edit_that_only_moves_code_analyzes_the_edited_file_alone() {
    let p = Project::new("cache_oracle_moves");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT101\", \"MUT111\", \"MUT112\", \"MUT121\", \"EFF101\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/conn.py", MOVES_CONN)
    .write("pkg/user.py", MOVES_USER)
    .write("pkg/models.py", MOVES_MODELS)
    .write("pkg/reader.py", MOVES_READER);
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--heuristic", "--fail-on", "warning"];
    let ((_, out, _), way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert!(out.contains("pkg/conn.py:10:13:"), "{out}");
    assert!(out.contains("`__new__` at line 26"), "{out}");
    let noted = |text: &str| format!("# a note\n{text}");
    let restart_noted = MOVES_CONN.replace(
        "        self.close()\n",
        "        self.close()\n        tries = 0\n",
    );
    let blank_noted = MOVES_MODELS.replace("    return p\n", "    n = 1\n    return p\n");
    // An edit of the connection's module also checks the caller's module again: its report
    // shows places in the edited one.
    let (alone, with_caller) = (
        "warm (1 file analyzed again, 0 judgments over the whole index)",
        "warm (2 files analyzed again, 0 judgments over the whole index)",
    );
    let steps = [
        (
            "a line above the module of the call cycle",
            "pkg/conn.py",
            noted(MOVES_CONN),
            with_caller,
        ),
        (
            "a line above the module of the declarations",
            "pkg/models.py",
            noted(MOVES_MODELS),
            alone,
        ),
        (
            "a local assignment in a member of the cycle",
            "pkg/conn.py",
            noted(&restart_noted),
            with_caller,
        ),
        (
            "a line above the module of the caller",
            "pkg/user.py",
            noted(MOVES_USER),
            alone,
        ),
        (
            "a local assignment below the construction",
            "pkg/models.py",
            noted(&blank_noted),
            alone,
        ),
        (
            "the module of the call cycle is as it was",
            "pkg/conn.py",
            MOVES_CONN.to_owned(),
            with_caller,
        ),
        (
            "the module of the declarations is as it was",
            "pkg/models.py",
            MOVES_MODELS.to_owned(),
            alone,
        ),
    ];
    for (name, rel, text, expected) in steps {
        p.write(rel, &text);
        let (_, way) = p.heki_incrementally(&cache, &check);
        assert_eq!(way, expected, "step `{name}`");
    }
    let ((_, out, _), _) = p.heki_incrementally(&cache, &check);
    assert!(out.contains("pkg/conn.py:10:13:"), "{out}");
}

/// A run counts the heuristic reports it withholds: after each edit, the cached run prints the
/// count a run with no cache prints.
#[test]
fn a_cached_run_counts_the_withheld_reports_of_each_edit() {
    // A wait whose length the caller passes, which may be zero: a heuristic `EFF101` report.
    const MAYBE: &str = "import time\n\n\nasync def handler(delay):\n    time.sleep(delay)\n";
    let p = Project::new("cache_oracle_withheld");
    p.write("a.py", MAYBE);
    let cache = p.dir.join(".heki_cache");
    let count = |p: &Project| {
        let ((code, out, err), _) = p.heki_incrementally(&cache, &["check"]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        err.lines()
            .find_map(|l| l.strip_prefix("Not shown: "))
            .and_then(|rest| rest.split(' ').next())
            .map(str::to_owned)
    };
    assert_eq!(count(&p).as_deref(), Some("1"));
    p.write("b.py", MAYBE);
    assert_eq!(count(&p).as_deref(), Some("2"));
    p.write("a.py", "async def handler(delay):\n    return delay\n");
    assert_eq!(count(&p).as_deref(), Some("1"));
    std::fs::remove_file(p.dir.join("b.py")).unwrap();
    assert_eq!(count(&p), None);
}

/// Twelve call sites in two files reach one waiting call and are counted as one report. When lines
/// move, first above that call and then in one of the files, the cached runs still fold them.
#[test]
fn a_cached_run_folds_the_withheld_reports_of_files_it_does_not_analyze_again() {
    let helper = "import time\n\n\ndef pause(delay):\n    time.sleep(delay)\n";
    let caller = format!(
        "from helper import pause\n\n\nasync def run(delay):\n{}",
        "    pause(delay)\n".repeat(6)
    );
    for config in ["", "target-version = \"py312\"\n"] {
        let p = Project::new("cache_oracle_withheld_folded");
        p.write("pyproject.toml", "[project]\nname = \"t\"\n");
        if !config.is_empty() {
            p.write("heki.toml", config);
        }
        p.write("helper.py", helper)
            .write("one.py", &caller)
            .write("two.py", &caller);
        let cache = p.dir.join(".heki_cache");
        let folded = |start: &str| {
            let ((code, out, err), way) = p.heki_incrementally(&cache, &["check"]);
            assert_eq!((code, out.as_str()), (0, ""), "{err}");
            assert!(err.contains("Not shown: 1 heuristic report(s)"), "{err}");
            assert!(way.starts_with(start), "{way}");
        };
        folded("cold");
        p.write("helper.py", &format!("# a note\n{helper}"));
        folded("warm (3 files analyzed again");
        p.write("one.py", &format!("# a note\n{caller}"));
        folded("warm (1 file analyzed again");
        // A run that prints no count analyzes no caller again for it.
        let args = ["check", "--no-heuristic"];
        assert!(p.heki_incrementally(&cache, &args).1.starts_with("cold"));
        p.write("helper.py", helper);
        let ((_, _, err), way) = p.heki_incrementally(&cache, &args);
        assert!(!err.contains("Not shown:"), "{err}");
        assert!(way.starts_with("warm (1 file analyzed again"), "{way}");
    }
}

/// A bare `# noqa` is a report under `"report"` while it hides one, which an edit of another file
/// brings and takes away.
#[test]
fn a_cached_run_reports_a_bare_noqa_while_it_hides_a_report() {
    let p = Project::new("cache_oracle_bare_noqa");
    p.write("heki.toml", "[lint]\ninline-suppressions = \"report\"\n")
        .write("hub.py", HUB)
        .write(
            "app.py",
            "from hub import wait\n\n\nasync def run() -> None:\n    wait()  # noqa\n",
        );
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--output-format", "concise"];
    for (n, (hub, code)) in [
        (HUB.to_owned(), 1),
        (HUB.replace("time.sleep(1)", "pass"), 0),
        (HUB.to_owned(), 1),
    ]
    .into_iter()
    .enumerate()
    {
        p.write("hub.py", &hub);
        let ((exit, out, err), way) = p.heki_incrementally(&cache, &check);
        assert_eq!(exit, code, "{out}{err}");
        let reported = "app.py:5:13: inline-suppression [error] `# noqa`";
        assert_eq!(out.starts_with(reported), code == 1, "{out}");
        assert!(
            way.starts_with(if n == 0 { "cold" } else { "warm" }),
            "{way}"
        );
    }
}

/// The entry of each file of a module name holds pass 1 of the module. When the implementation
/// goes, the stub left beside it holds the pass 1 the module has now, though the stub does not
/// parse and no edit reaches it: a later run reading the module completes against it.
#[test]
fn a_stub_left_by_its_implementation_holds_the_pass_1_of_its_module() {
    let p = Project::new("cache_oracle_stub_left");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write(
            "pkg/impl.py",
            "import time


class Slow:
    def wait(self) -> None:
        time.sleep(1)
",
        )
        .write(
            "pkg/mod.py",
            "from pkg.impl import Slow


def make() -> Slow:
    return Slow()


def call(f):
    f()


def call_through(g):
    call(g)
",
        )
        .write("pkg/mod.pyi", "def broken(:\n")
        .write(
            "pkg/user.py",
            "from pkg.mod import make

box = make()


async def go() -> None:
    box.wait()
",
        )
        .write("pkg/other.py", "def f() -> int:\n    return 1\n");
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--heuristic", "--fail-on", "warning"];
    let (first, way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert!(first.1.contains("EFF101"), "{first:?}");
    // A declaration edit after the cold run records what the checks read.
    p.write(
        "pkg/other.py",
        "def f() -> int:\n    return 1\n\n\ndef g() -> int:\n    return 2\n",
    );
    let (_, way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("warm"), "{way}");
    std::fs::remove_file(p.dir.join("pkg/mod.py")).unwrap();
    let (gone, way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("warm"), "{way}");
    assert!(!gone.1.contains("EFF101"), "{gone:?}");
    p.write(
        "pkg/user.py",
        "from pkg.mod import make\n\nbox = make()\n\n\nasync def go() -> None:\n    box.wait()\n# a note\n",
    );
    let (_, way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("warm"), "{way}");
}

/// The warning on an `import-boundaries` contract whose walks stop at their budget comes back
/// with the kept analysis while no judgment over the whole index runs again, and is judged again
/// after an edit of the imports, as a run with no cache gives it.
#[test]
fn a_cached_run_warns_about_an_import_contract_whose_walks_stop_early() {
    let p = Project::new("cache_oracle_reach_budget");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-json\"\nimporters = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\n",
    )
    .write("c/__init__.py", "");
    let modules = 400;
    let link = |i: usize| match i + 1 < modules {
        true => format!("import c.m{}\n", i + 1),
        false => "import json\n".to_owned(),
    };
    for i in 0..modules {
        p.write(&format!("c/m{i}.py"), &link(i));
    }
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--heuristic", "--fail-on", "warning"];
    let warning = "the `import-boundaries` contract `no-json` judged";
    let ((_, _, err), way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert!(err.contains(warning), "{err}");
    p.write("c/m5.py", &format!("# a note\n{}", link(5)));
    let ((_, _, err), way) = p.heki_incrementally(&cache, &check);
    assert!(way.ends_with(" 0 judgments over the whole index)"), "{way}");
    assert!(err.contains(warning), "{err}");
    // `json` ends a chain of 41 modules, and nothing the others reach: the budget covers them.
    p.write("c/m40.py", "import json\n").write("c/m399.py", "");
    let ((_, _, err), way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("warm"), "{way}");
    assert!(!err.contains(warning), "{err}");
}

/// A file an ignore file leaves out is no part of the result a cache keeps: the run that takes the
/// result looks up the files the imports name, so it says of one created since what a run with no
/// cache says.
#[test]
fn a_cached_run_names_an_imported_file_left_out_since() {
    let p = Project::new("cache_oracle_left_out");
    p.write(
        "heki.toml",
        "[[call-owners]]\nname = \"w\"\ntargets = [\"c.b.go\"]\nallowed-callers = []\n",
    )
    .write("c/b.py", "def go() -> None: ...\n")
    .write(".hekiignore", "config.py\n")
    .write("c/__init__.py", "")
    .write("c/a.py", "import c.config\n");
    let cache = p.dir.join(".heki_cache");
    let said = "`c.config` (c/config.py, by an ignore file)";
    let ((_, _, err), way) = p.heki_incrementally(&cache, &["check"]);
    assert!(
        way.starts_with("cold") && !err.contains(said),
        "{way}: {err}"
    );
    p.write("c/config.py", "");
    let ((_, _, err), way) = p.heki_incrementally(&cache, &["check"]);
    assert!(way == "hit" && err.contains(said), "{way}: {err}");
    // One file is analyzed again, and the package binds the name of the file left out.
    for (package, importer, named) in [
        ("", "import c\n", false),
        ("", "__import__('c.config')\n", true),
        ("", "from c import config\n", true),
        ("config = 1\n", "from c import config\n", false),
    ] {
        p.write("c/__init__.py", package).write("c/a.py", importer);
        let ((_, _, err), way) = p.heki_incrementally(&cache, &["check"]);
        assert!(way.starts_with("warm"), "{way}: {err}");
        assert_eq!(err.contains(said), named, "{package}{importer}: {err}");
    }
}

/// A contract on imports judges the module of a file left out, so one that comes or goes is a part
/// of the result.
#[test]
fn a_cached_run_judges_the_import_of_a_file_left_out_since() {
    for reach in ["statement", "all"] {
        let p = Project::new(&format!("cache_oracle_left_out_{reach}"));
        p.write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"w\"\nlayers = [\"*.api\", \"low\"]\nreach = \"{reach}\"\n"),
        )
        .write(".hekiignore", "api.py\n")
        .write("pkg/__init__.py", "")
        .write("low.py", "from pkg import api\n");
        let cache = p.dir.join(".heki_cache");
        let check = ["check", "--output-format", "concise"];
        let judged = || {
            let ((_, out, _), way) = p.heki_incrementally(&cache, &check);
            (out.contains("IMP201"), way)
        };
        assert!(!judged().0);
        p.write("pkg/api.py", "");
        assert!(judged().0);
        p.write("low.py", "from pkg import api\n\nused = api\n");
        let (reported, way) = judged();
        assert!(reported && way.starts_with("warm"), "{way}");
        std::fs::remove_file(p.dir.join("pkg/api.py")).unwrap();
        assert!(!judged().0);
    }
}

/// The modules left out are those of the source roots of today: a package that moves to another
/// root keeps its name and theirs.
#[test]
fn a_cached_run_judges_a_file_left_out_that_moved_with_its_package() {
    let p = Project::new("cache_oracle_left_out_moved");
    p.write(
        "heki.toml",
        "src = [\"one\", \"two\", \".\"]\n\n[[import-boundaries]]\nname = \"w\"\nlayers = [\"*.api\", \"low\"]\n",
    )
    .write(".hekiignore", "api.py\n")
    .write("one/pkg/__init__.py", "")
    .write("one/pkg/api.py", "")
    .write("two/other.py", "")
    .write("low.py", "");
    let cache = p.dir.join(".heki_cache");
    let check = ["check", "--output-format", "concise"];
    p.heki_incrementally(&cache, &check);
    std::fs::rename(p.dir.join("one/pkg"), p.dir.join("two/pkg")).unwrap();
    p.write("low.py", "from pkg import api\n");
    let ((_, out, _), way) = p.heki_incrementally(&cache, &check);
    assert!(
        way.starts_with("warm") && out.contains("IMP201"),
        "{way}: {out}"
    );
}

/// Whether an entry of `producers` or `invalidators` starts with a module outside the project follows
/// from the imports of every file: an edit that settles it otherwise analyzes the whole project, and
/// any other edit does not.
#[test]
fn a_cached_run_after_an_import_settles_an_entry_prints_what_a_run_with_no_cache_prints() {
    let p = project("cache_oracle_modules_outside");
    p.write(
        "pyproject.toml",
        &format!(
            "{CONFIG}\n[[tool.heki.readonly-returns]]\nname = \"mail\"\nproducers = [\"mail.*\"]\n\n[[tool.heki.invalidation]]\nname = \"price\"\ntargets = [\"Price.price\"]\ninvalidators = [\"mail.*\"]\n"
        ),
    );
    let using = "class Plan:\n    def mail(self) -> dict[str, int]:\n        return {\"a\": 1}\n\n\nclass Price:\n    def __init__(self) -> None:\n        self.price = 0\n\n\ndef f(plan: Plan) -> None:\n    got = plan.mail()\n    got[\"b\"] = 2\n\n\ndef g(price: Price, plan: Plan) -> None:\n    price.price += 1\n    plan.mail()\n";
    p.write("pkg/shop.py", using).write("pkg/web.py", "");
    run_steps(
        &p,
        &[
            step(
                "a file imports another module",
                vec![write("pkg/web.py", "import post\n")],
                Way::Warm(&["pkg/web.py"]),
            ),
            step(
                "it imports the module the entries start with",
                vec![write("pkg/web.py", "import mail\n")],
                Way::Cold,
            ),
            step(
                "the shop changes",
                vec![write(
                    "pkg/shop.py",
                    format!("{using}    price.price += 1\n"),
                )],
                Way::Warm(&["pkg/shop.py"]),
            ),
            step(
                "a function imports the module by name instead",
                vec![write(
                    "pkg/web.py",
                    "def get():\n    return __import__(\"mail\")\n",
                )],
                Way::Warm(&["pkg/web.py"]),
            ),
            step("the import goes", vec![write("pkg/web.py", "")], Way::Cold),
        ],
    );
}

/// The domains a `{name}` of a contract table stands for are a part of the configuration: a new
/// one analyzes the whole project, and an edit in a known one does not.
#[test]
fn a_cached_run_after_a_domain_comes_or_goes_prints_what_a_run_with_no_cache_prints() {
    let p = project("cache_oracle_names");
    p.write(
        "pyproject.toml",
        &format!(
            "{CONFIG}\n[[tool.heki.write-owners]]\nname = \"domain-state\"\ntargets = [\"org.{{domain}}.model.State.*\"]\nallowed-writers = [\"org.{{domain}}.store.*\"]\nunused-allowances = \"warning\"\n"
        ),
    );
    let model = "class State:\n    value = 0\n";
    let writes = |domain: &str| {
        format!(
            "from org.{domain}.model import State\n\n\ndef put(state: State) -> None:\n    state.value = 1\n"
        )
    };
    p.write("org/d00/model.py", model)
        .write("org/d01/model.py", model)
        .write("org/d00/store.py", &writes("d00"));
    run_steps(
        &p,
        &[
            step(
                "a store writes the state of another domain",
                vec![write("org/d00/store.py", writes("d01"))],
                Way::Warm(&["org/d00/store.py"]),
            ),
            step(
                "a file in a known domain",
                vec![write("org/d01/store.py", writes("d01"))],
                Way::Warm(&["org/d01/store.py"]),
            ),
            step(
                "a new domain",
                vec![write("org/d02/model.py", model)],
                Way::Cold,
            ),
            step(
                "a store writes its state",
                vec![write("org/d00/store.py", writes("d02"))],
                Way::Warm(&["org/d00/store.py"]),
            ),
            step(
                "the domain goes",
                vec![Edit::Remove("org/d02/model.py")],
                // The cache still has the analysis under the domains there are now.
                Way::Warm(&["org/d00/store.py"]),
            ),
        ],
    );
}

/// The configuration of a project with two source roots, one of whose rules is `rule`.
fn two_roots(rule: &str) -> String {
    format!(
        "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"a\", \"b\"]\n\n[tool.heki.lint]\nselect = [\"{rule}\"]\n"
    )
}

/// A class with a cached property whose method `change` runs `change`.
fn cached_total(change: &str) -> String {
    format!(
        "from functools import cached_property\n\n\nclass Cache:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n    @cached_property\n    def total(self) -> int:\n        return sum(self.items)\n\n    def change(self) -> None:\n        {change}\n"
    )
}

/// Runs `heki check` in `p` with the cache in its folder, compared with a run with no cache: the
/// files with reports, and the way the run took.
fn reported_files(p: &Project) -> (BTreeSet<String>, String) {
    let args = ["check", "--heuristic", "--output-format", "concise"];
    let ((_, out, _), way) = p.heki_incrementally(&p.dir.join(".heki_cache"), &args);
    let files = (out.lines()).filter_map(|line| Some(line.split_once(".py:")?.0.to_owned()));
    (files.collect(), way)
}

/// A rule that reports a method once reports it in one of the files that define it. Whichever of
/// them changes or goes, the report is where a run with no cache has it, and in no other file.
#[test]
fn a_report_on_a_method_two_files_define_is_in_one_of_them() {
    let text = cached_total("self.items.append(1)");
    let (first, second) = ("a/main.py", "b/main.py");
    let p = Project::new("cache_oracle_method_twice");
    p.write("pyproject.toml", &two_roots("MUT101"))
        .write(first, &text)
        .write(second, &text);
    let (files, way) = reported_files(&p);
    assert!(way.starts_with("cold"), "{way}");
    assert_eq!(files.len(), 1, "{files:?}");
    let edits = [
        (first, Some(format!("{text}\n\nONE = 1\n"))),
        (second, Some(format!("# A line.\n{text}"))),
        (first, Some(cached_total("return None"))),
        (first, Some(text.clone())),
        (first, None),
        (first, Some(text.clone())),
        (second, None),
    ];
    for (path, edit) in edits {
        match edit {
            Some(text) => _ = p.write(path, &text),
            None => std::fs::remove_file(p.dir.join(path)).unwrap(),
        }
        let (files, way) = reported_files(&p);
        assert!(way.starts_with("warm"), "{way}");
        assert_eq!(files.len(), 1, "{path}: {files:?}");
    }
}

/// What a method does that two files define otherwise is what either of them does, for the checks
/// of the other files too.
#[test]
fn a_method_two_files_define_does_what_either_does() {
    let reader = "from model import Cache\n\n\ndef read(cache: Cache) -> int:\n    before = cache.total\n    cache.change()\n    return before + cache.total\n";
    let p = Project::new("cache_oracle_other_method");
    p.write("pyproject.toml", &two_roots("MUT111"))
        .write("a/model.py", &cached_total("self.items.append(1)"))
        .write("b/model.py", &cached_total("return None"))
        .write("a/reader.py", reader);
    let read = BTreeSet::from(["a/reader".to_owned()]);
    let (files, way) = reported_files(&p);
    assert!(way.starts_with("cold"), "{way}");
    assert_eq!(files, read);
    p.write("a/reader.py", &format!("{reader}\n\nONE = 1\n"));
    let (files, way) = reported_files(&p);
    assert!(way.starts_with("warm"), "{way}");
    assert_eq!(files, read);
    std::fs::remove_file(p.dir.join("a/model.py")).unwrap();
    let (files, way) = reported_files(&p);
    assert!(way.starts_with("warm"), "{way}");
    assert_eq!(files, BTreeSet::new());
}

/// A private coroutine that only sync functions drive by hand runs on no event loop. Of two files
/// defining the function that calls it, the calls of both count, whichever of them changed.
#[test]
fn a_coroutine_is_driven_by_the_calls_of_both_files_of_a_module() {
    let runner = |body: &str| format!("from worker import _drive\n\n\ndef run():\n    {body}\n");
    let drives = "_drive().send(None)";
    let p = Project::new("cache_oracle_drivers");
    p.write("pyproject.toml", &two_roots("EFF101"))
        .write(
            "b/worker.py",
            "import time\n\n\nasync def _drive():\n    time.sleep(1)\n",
        )
        .write("a/lib.py", &runner(drives))
        .write("b/lib.py", &runner("pass"));
    let (files, _) = reported_files(&p);
    assert_eq!(files, BTreeSet::new());
    for (path, body, on_a_loop) in [
        ("b/lib.py", "return 1", false),
        ("b/lib.py", drives, false),
        ("b/lib.py", "return 1", false),
        ("b/lib.py", "return _drive()", true),
        ("a/lib.py", "return 1", true),
        ("b/lib.py", drives, false),
        ("b/lib.py", "return 1", true),
        ("a/lib.py", drives, false),
    ] {
        p.write(path, &runner(body));
        let (files, way) = reported_files(&p);
        assert!(way.starts_with("warm"), "{way}");
        assert_eq!(files.contains("b/worker"), on_a_loop, "{path}: {body}");
    }
}

/// A project in which the reports of one file depend on a function it does not call, and the edit of
/// that function, which changes no fact of the functions in the file.
struct ReadElsewhere {
    /// The rule and the contract that read it.
    config: &'static str,
    files: &'static [(&'static str, &'static str)],
    /// The file edited, with its text after the edit.
    edited: (&'static str, &'static str),
    /// The file with the report after the edit.
    reported: &'static str,
}

const NAP_AND_WAIT: &str = "import time


def nap() -> None:
    time.sleep(1)


def wait() -> None:
    time.sleep(1)
";
const LOADED_BASE: &str = "from functools import cached_property


class Base:
    def __init__(self) -> None:
        self.rows: list[int] = []
        self._load()

    def _load(self) -> None:
        self._decode()

    def _decode(self) -> None:
        pass

    @cached_property
    def size(self) -> int:
        return len(self.rows)
";
const SIZED_MODEL: &str = "from functools import cached_property


class Model:
    def __init__(self) -> None:
        self.rows: list[int] = []

    @cached_property
    def size(self) -> int:
        return len(self.rows)

    def _add(self) -> None:
        self.rows.append(1)

    def add(self) -> None:
        self._add()
        self.__dict__.pop(\"size\", None)
";

const SIZED_BY_PROPERTY: &str = "class Sized:
    @property
    def size(self) -> int:
        return 1

    @size.setter
    def size(self, value: int) -> None:
        self.count = value
";

const NAMED: &str = "class Named:
    def __init__(self, name):
        self.name = name

    def rename(self, name):
        self.name = name
";
const LABELED: &str = "from pkg.named import Named


class Labeled(Named):
    pass
";

/// The same instance attribute behind a cached property (`MUT101`), and a subclass elsewhere that
/// writes it and one that does not.
const NAMED_CACHED: &str = "from functools import cached_property


class Named:
    def __init__(self, name):
        self.name = name

    @cached_property
    def label(self):
        return self.name.upper()
";
const RENAMED: &str = "from named import Named


class Renamed(Named):
    def rename(self, name):
        self.name = name
";
const RENAMED_SILENT: &str = "from named import Named


class Renamed(Named):
    def rename(self, name):
        return name
";
const TWO_ROOTS: &str = "select = [\"MUT101\"]

[tool.heki]
src = [\"a\", \"b\"]
";

const READ_ELSEWHERE: &[ReadElsewhere] = &[
    // A boundary reaches a call it forbids beside one it allows, two calls below its scope.
    ReadElsewhere {
        config: "select = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"root.run\"]\nforbid = [\"sleep\"]\nallow-calls = [\"helpers.nap\"]\n",
        files: &[
            ("helpers.py", NAP_AND_WAIT),
            (
                "root.py",
                "from bridge import bridge\n\n\ndef run() -> None:\n    bridge()\n",
            ),
            (
                "bridge.py",
                "from mid import relay\n\n\ndef bridge() -> None:\n    relay()\n",
            ),
            (
                "mid.py",
                "from helpers import nap\n\n\ndef relay() -> None:\n    nap()\n",
            ),
        ],
        edited: (
            "mid.py",
            "from helpers import nap, wait\n\n\ndef relay() -> None:\n    nap()\n    wait()\n",
        ),
        reported: "root",
    },
    // A property a scope assigns starts to change more than its object.
    ReadElsewhere {
        config: "select = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-state\"\nscopes = [\"use\"]\nforbid = [\"global-state\", \"unknown\"]\nunresolved = \"report\"\n",
        files: &[
            ("sized.py", SIZED_BY_PROPERTY),
            (
                "use.py",
                "from sized import Sized\n\n\ndef fill() -> None:\n    it = Sized()\n    it.size = 2\n",
            ),
        ],
        edited: (
            "sized.py",
            "class Sized:\n    @property\n    def size(self) -> int:\n        return 1\n\n    @size.setter\n    def size(self, value: int) -> None:\n        global N\n        N = 1\n        self.count = value\n",
        ),
        reported: "use",
    },
    // A helper above the one that writes no longer runs during the initialization alone.
    ReadElsewhere {
        config: "select = [\"MUT101\"]\n",
        files: &[
            ("base.py", LOADED_BASE),
            (
                "child.py",
                "from base import Base\n\n\nclass Child(Base):\n    def _decode(self) -> None:\n        self.rows.append(1)\n",
            ),
            (
                "other.py",
                "from child import Child\n\n\ndef again(it: Child) -> None:\n    pass\n",
            ),
        ],
        edited: (
            "other.py",
            "from child import Child\n\n\ndef again(it: Child) -> None:\n    it._load()\n",
        ),
        reported: "child",
    },
    // A private writer gets a caller that does not remove the kept value.
    ReadElsewhere {
        config: "select = [\"MUT111\"]\n",
        files: &[
            ("model.py", SIZED_MODEL),
            (
                "use.py",
                "from model import Model\n\n\ndef run(it: Model) -> int:\n    return it.size\n",
            ),
            ("other.py", "from model import Model\n"),
        ],
        edited: (
            "other.py",
            "from model import Model\n\n\ndef again(it: Model) -> None:\n    it._add()\n",
        ),
        reported: "use",
    },
    // What a property returns becomes a kept list, two calls below it.
    ReadElsewhere {
        config: "select = [\"MUT114\"]\n",
        files: &[
            (
                "low.py",
                "from functools import lru_cache\n\n\n@lru_cache\ndef kept() -> list[int]:\n    return [1]\n",
            ),
            (
                "rows.py",
                "from low import kept\n\n\ndef rows() -> list[int]:\n    found = kept()\n    found = [2]\n    return found\n",
            ),
            (
                "box.py",
                "from rows import rows\n\n\nclass Box:\n    @property\n    def held(self) -> list[int]:\n        out = rows()\n        return out\n",
            ),
            (
                "use.py",
                "from box import Box\n\n\ndef grow(box: Box) -> None:\n    box.held.append(1)\n",
            ),
        ],
        edited: (
            "rows.py",
            "from low import kept\n\n\ndef rows() -> list[int]:\n    found = [2]\n    found = kept()\n    return found\n",
        ),
        reported: "use",
    },
    // A handler between an entry point and the call no longer takes the exception.
    ReadElsewhere {
        config: "select = [\"EFF121\"]\n\n[tool.heki.lint.exceptions]\nentries = [\"main.main\"]\n",
        files: &[
            (
                "read.py",
                "import json\n\n\ndef read(text: str) -> object:\n    return json.loads(text)\n",
            ),
            (
                "mid.py",
                "from read import read\n\n\ndef relay(text: str) -> None:\n    try:\n        read(text)\n    except ValueError:\n        pass\n",
            ),
            (
                "main.py",
                "from mid import relay\n\n\ndef main(text: str) -> None:\n    relay(text)\n",
            ),
        ],
        edited: (
            "mid.py",
            "from read import read\n\n\ndef relay(text: str) -> None:\n    try:\n        read(text)\n    except TypeError:\n        pass\n",
        ),
        reported: "read",
    },
    // A function two calls below a loop over the rows of a query reads a relation in the place of
    // another attribute, which changes no summary.
    ReadElsewhere {
        config: "select = [\"EFF126\"]\n",
        files: &[
            (
                "models.py",
                "from sqlalchemy import Column, ForeignKey, Integer\nfrom sqlalchemy.orm import DeclarativeBase, relationship\n\n\nclass Base(DeclarativeBase):\n    pass\n\n\nclass Bill(Base):\n    __tablename__ = \"bill\"\n    id = Column(Integer, primary_key=True)\n    lines = relationship(\"Line\", lazy=\"select\")\n\n\nclass Line(Base):\n    __tablename__ = \"line\"\n    bill_id = Column(ForeignKey(\"bill.id\"))\n",
            ),
            (
                "root.py",
                "from sqlalchemy import select\nfrom sqlalchemy.orm import Session\n\nfrom models import Bill\nfrom view import view\n\n\ndef run(session: Session) -> None:\n    for bill in session.scalars(select(Bill)).all():\n        view(bill)\n",
            ),
            (
                "view.py",
                "from total import total\n\n\ndef view(bill):\n    return total(bill)\n",
            ),
            ("total.py", "def total(bill):\n    return len(bill.names)\n"),
        ],
        edited: ("total.py", "def total(bill):\n    return len(bill.lines)\n"),
        reported: "root",
    },
    // A function that also calls a generator no longer hands it on.
    ReadElsewhere {
        config: "select = [\"EFF119\"]\n",
        files: &[
            (
                "gen.py",
                "import anyio\n\n\nasync def stream():\n    async with anyio.create_task_group():\n        yield 1\n",
            ),
            (
                "app.py",
                "from fastapi import Depends\n\nfrom gen import stream\n\n\ndef use():\n    stream()\n    Depends(stream)\n",
            ),
        ],
        edited: (
            "app.py",
            "from fastapi import Depends\n\nfrom gen import stream\n\n\ndef use():\n    stream()\n",
        ),
        reported: "gen",
    },
    // Only one of the `class` statements of the class with the write names the base.
    ReadElsewhere {
        config: "select = [\"MUT101\"]\n",
        files: &[
            ("named.py", NAMED_CACHED),
            (
                "sub.py",
                "from os import environ\n\nfrom named import Named\n\nif environ.get(\"FAST\"):\n\n    class Renamed(Named):\n        def rename(self, name):\n            return name\n\nelse:\n\n    class Renamed:\n        pass\n",
            ),
        ],
        edited: (
            "sub.py",
            "from os import environ\n\nfrom named import Named\n\nif environ.get(\"FAST\"):\n\n    class Renamed(Named):\n        def rename(self, name):\n            self.name = name\n\nelse:\n\n    class Renamed:\n        pass\n",
        ),
        reported: "sub",
    },
    // The file defining the module of the base holds no class: another one of the module does.
    ReadElsewhere {
        config: TWO_ROOTS,
        files: &[
            ("a/named.py", NAMED_CACHED),
            ("b/named.py", ""),
            ("b/sub.py", RENAMED_SILENT),
        ],
        edited: ("b/sub.py", RENAMED),
        reported: "b/sub",
    },
    // That base gets its first method, which changes no declaration of its module.
    ReadElsewhere {
        config: TWO_ROOTS,
        files: &[
            ("a/named.py", "class Named:\n    pass\n"),
            ("b/named.py", ""),
            ("b/sub.py", RENAMED),
        ],
        edited: ("a/named.py", NAMED_CACHED),
        reported: "b/sub",
    },
    // The name of the class with the write is bound to another class after it.
    ReadElsewhere {
        config: "select = [\"MUT101\"]\n",
        files: &[
            ("named.py", NAMED_CACHED),
            ("other.py", "class Renamed:\n    pass\n"),
            (
                "sub.py",
                "from named import Named\n\n\nclass Renamed(Named):\n    def rename(self, name):\n        return name\n\n\nLocal = Renamed\nfrom other import Renamed\n",
            ),
        ],
        edited: (
            "sub.py",
            "from named import Named\n\n\nclass Renamed(Named):\n    def rename(self, name):\n        self.name = name\n\n\nLocal = Renamed\nfrom other import Renamed\n",
        ),
        reported: "sub",
    },
    // A subclass gets its first method in the file that does not define its module.
    ReadElsewhere {
        config: TWO_ROOTS,
        files: &[
            ("a/pkg/__init__.py", ""),
            ("b/pkg/__init__.py", ""),
            ("a/pkg/named.py", NAMED),
            ("a/pkg/labeled.py", LABELED),
            ("b/pkg/labeled.py", LABELED),
        ],
        edited: (
            "a/pkg/labeled.py",
            "from functools import cached_property\n\nfrom pkg.named import Named\n\n\nclass Labeled(Named):\n    @cached_property\n    def label(self):\n        return self.name.upper()\n",
        ),
        reported: "a/pkg/named",
    },
    // The same with a hash.
    ReadElsewhere {
        config: "select = [\"MUT107\"]\n\n[tool.heki]\nsrc = [\"a\", \"b\"]\n",
        files: &[
            ("a/pkg/__init__.py", ""),
            ("b/pkg/__init__.py", ""),
            ("a/pkg/named.py", NAMED),
            ("a/pkg/labeled.py", LABELED),
            ("b/pkg/labeled.py", LABELED),
        ],
        edited: (
            "a/pkg/labeled.py",
            "from pkg.named import Named\n\n\nclass Labeled(Named):\n    def __hash__(self):\n        return hash(self.name)\n",
        ),
        reported: "a/pkg/named",
    },
];

/// A report reads the code of functions its file does not call, who calls them, and what they
/// return: the file is checked again when one of these changes.
#[test]
fn a_file_is_checked_again_when_what_it_read_of_a_function_changes() {
    for (n, case) in READ_ELSEWHERE.iter().enumerate() {
        let p = Project::new(&format!("cache_oracle_read_elsewhere_{n}"));
        let config = format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\n{}",
            case.config
        );
        p.write("pyproject.toml", &config);
        for (path, text) in case.files {
            p.write(path, text);
        }
        let (path, text) = case.edited;
        let before = (case.files.iter())
            .find(|(file, _)| *file == path)
            .unwrap()
            .1;
        assert_eq!(reported_files(&p).0, BTreeSet::new(), "{path}");
        for (text, reported) in [(text, Some(case.reported)), (before, None)] {
            p.write(path, text);
            let (files, way) = reported_files(&p);
            assert!(way.starts_with("warm"), "{path}: {way}");
            assert_eq!(Vec::from_iter(files), Vec::from_iter(reported), "{path}");
        }
    }
}

/// Two source roots hold the module of a function that tests a sentinel: the tests of the one that
/// defines it count, and a report in a third file follows when that file goes and comes back.
#[test]
fn a_sentinel_test_counts_when_the_other_file_of_its_module_is_gone() {
    let given = |sentinel: &str| {
        format!(
            "from marked_spec import Spec\nfrom marks import MISSING\n\n\ndef given(spec: Spec) -> bool:\n    return spec.value is not {sentinel}\n"
        )
    };
    let p = Project::new("cache_oracle_sentinel_two_roots");
    p.write("pyproject.toml", &two_roots("MUT118"))
        .write("a/marks.py", "MISSING = object()\n")
        .write("a/marked_spec.py", "from dataclasses import dataclass\n\nfrom marks import MISSING\n\n\n@dataclass\nclass Spec:\n    name: str\n    value: object = MISSING\n")
        .write("a/copies.py", "import copy\n\nfrom marked_spec import Spec\n\n\ndef isolated(spec: Spec) -> Spec:\n    return copy.deepcopy(spec)\n")
        .write("a/given.py", &given("MISSING"))
        .write("b/given.py", &given("None"));
    assert_eq!(reported_files(&p).0, BTreeSet::new());
    for _ in 0..2 {
        std::fs::remove_file(p.dir.join("b/given.py")).unwrap();
        assert_eq!(Vec::from_iter(reported_files(&p).0), ["a/copies"]);
        p.write("b/given.py", &given("None"));
        assert_eq!(reported_files(&p).0, BTreeSet::new());
    }
}

/// What another file decides of a report is its tier or its help alone: whether some function
/// removes the value a lazy setup keeps, and which functions announce a write that their callees
/// may announce for them. The report is made again all the same.
#[test]
fn a_report_gets_the_tier_and_the_help_another_file_decides() {
    let lazy = "import functools\n\n\nclass Lazy:\n    def __init__(self, raw: dict[str, str]) -> None:\n        self.raw = raw\n\n    @functools.cached_property\n    def loaded(self) -> bool:\n        self.raw = {\"k\": \"v\"}\n        return True\n\n    @functools.cached_property\n    def features(self) -> str:\n        if self.loaded:\n            return self.raw.get(\"k\", \"\")\n        return self.raw.get(\"k\", \"\")\n";
    let forget = |body: &str| format!("def forget(obj) -> None:\n    {body}\n");
    let tell = |body: &str| {
        format!(
            "from order import Order\n\n\ndef tell(order: Order) -> None:\n    {body}\n    return None\n"
        )
    };
    let p = Project::new("cache_oracle_tier_and_help");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT101\", \"MUT111\", \"MUT208\"]\n\n[[tool.heki.invalidation]]\nname = \"items\"\ntargets = [\"order.Order.items\"]\ninvalidators = [\"order.Order.changed\"]\n",
    )
    .write("lazy.py", lazy)
    .write(
        "show.py",
        "from lazy import Lazy\n\n\ndef show(lazy: Lazy) -> str:\n    return lazy.features\n",
    )
    .write("forget.py", &forget("del obj.loaded"))
    .write(
        "order.py",
        "class Order:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n    def changed(self) -> None:\n        pass\n",
    )
    .write("tell.py", &tell("order.changed()"))
    .write(
        "add.py",
        "from order import Order\nfrom tell import tell\n\n\ndef add(order: Order) -> None:\n    order.items = [1]\n    tell(order)\n",
    )
    .write(
        "drop.py",
        "from order import Order\n\n\ndef drop(order: Order) -> None:\n    order.items = []\n",
    );
    let args = ["check", "--heuristic"];
    let run = || {
        let ((_, out, _), way) = p.heki_incrementally(&p.dir.join(".heki_cache"), &args);
        (
            out.matches(") [error] ").count(),
            out.contains("examples only: `add.add`"),
            way,
        )
    };
    let (exact, named, way) = run();
    assert!(way.starts_with("cold"), "{way}");
    assert_eq!((exact, named), (2, true));
    for (path, text, exact, named) in [
        ("forget.py", forget("return None"), 0, true),
        ("forget.py", forget("del obj.loaded"), 2, true),
        (
            "tell.py",
            tell("if len(order.items) > 1:\n        order.changed()"),
            2,
            false,
        ),
        ("tell.py", tell("order.changed()"), 2, true),
    ] {
        p.write(path, &text);
        let (exact_now, named_now, way) = run();
        assert!(way.starts_with("warm"), "{way}");
        assert_eq!((exact_now, named_now), (exact, named), "{path}");
    }
}

/// A statement that does nothing, put before the others of a method, changes no fact of it: the
/// file whose boundary read the method is not checked again.
#[test]
fn a_statement_in_front_that_does_nothing_checks_no_other_file_again() {
    let named = |front: &str| {
        format!(
            "class Named:\n    def __init__(self, name: str) -> None:\n        self.name = name\n\n\nclass Text(Named):\n    def __init__(self, name: str) -> None:\n{front}        super().__init__(name)\n"
        )
    };
    let p = Project::new("cache_oracle_statement_in_front");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"no-sleep\"\nscopes = [\"use.run\"]\nforbid = [\"sleep\", \"unknown\"]\nallow-calls = [\"helpers.*\"]\nunresolved = \"report\"\n",
    )
    .write("named.py", &named(""))
    .write(
        "use.py",
        "from named import Text\n\n\ndef run() -> None:\n    Text(\"a\")\n",
    );
    assert_eq!(reported_files(&p).0, BTreeSet::new());
    p.write("named.py", &named("        kind = 1\n"));
    let (files, way) = reported_files(&p);
    assert_eq!(files, BTreeSet::new());
    assert!(way.starts_with("warm (1 file "), "{way}");
    // A call in its place is one: the boundary reads what it does.
    p.write(
        "named.py",
        &named("        import time\n\n        time.sleep(1)\n"),
    );
    let (files, way) = reported_files(&p);
    assert_eq!(Vec::from_iter(files), ["use"], "{way}");
}

/// Code that becomes the `__main__` block of its module, or is none any more, makes no other fact
/// of the module: the call below it that raises on input is reported in its own file all the same.
#[test]
fn a_block_that_becomes_the_main_block_reports_what_it_reaches() {
    let main = |guard: &str| {
        format!(
            "import sys\n\nfrom pkg.reading import read\n\nTESTING = False\n\nif {guard}:\n    read(sys.argv[1])\n"
        )
    };
    let p = Project::new("cache_oracle_main_block");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF121\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/reading.py",
        "import json\n\n\ndef read(text: str) -> object:\n    return json.loads(text)\n",
    )
    .write("pkg/run.py", &main("not TESTING"));
    let (files, _) = reported_files(&p);
    assert_eq!(files, BTreeSet::new());
    for (guard, reported) in [
        ("__name__ == \"__main__\"", &["pkg/reading"][..]),
        ("not TESTING", &[]),
    ] {
        p.write("pkg/run.py", &main(guard));
        let (files, way) = reported_files(&p);
        assert!(way.starts_with("warm"), "{way}");
        assert_eq!(Vec::from_iter(files), reported, "{guard}");
    }
}

/// A rule option that names nothing fails a run that finds no file to check, as it fails one of
/// files.
#[test]
fn a_run_with_no_file_to_check_reads_the_rule_options() {
    let p = Project::new("cache_oracle_no_file");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.imports]\ncycle-edges = [\"typo\"]\n",
    );
    let cache = p.dir.join(".heki_cache");
    let check = |reported: &str| {
        let ((code, out, err), _) = p.heki_incrementally(&cache, &["check"]);
        assert_eq!(code, 2, "{reported}: {out}{err}");
        assert!(err.contains("cycle-edges"), "{reported}: {err}");
    };
    check("no file");
    p.write("broken.py", "def broken(:\n");
    check("a file that does not parse");
}

/// A project whose `scopes` files each call one function of a chain of `helpers` that an effect
/// boundary allows: the search past the `i`th takes `3 * (helpers - 1 - i) + 1` steps, and no
/// function of the chain does what the boundary forbids, so the entry allows nothing.
fn scopes_above_a_chain(name: &str, scopes: usize, helpers: usize) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"scopes\"\nscopes = [\"pkg.scope_*.run\"]\nforbid = [\"sleep\"]\nallow-calls = [\"pkg.helpers.step_*\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "");
    let chain: Vec<String> = (0..helpers)
        .map(|i| match i + 1 {
            next if next < helpers => {
                format!("def step_{i}() -> None:\n    step_{next}()\n")
            }
            _ => format!("def step_{i}() -> None:\n    return None\n"),
        })
        .collect();
    p.write("pkg/helpers.py", &chain.join("\n\n"));
    for i in 0..scopes {
        p.write(&format!("pkg/scope_{i}.py"), &scope_above_a_chain(i));
    }
    p
}

fn scope_above_a_chain(i: usize) -> String {
    format!("from pkg.helpers import step_{i}\n\n\ndef run() -> None:\n    step_{i}()\n")
}

/// `heki check` in `p` with the cache in its folder, compared with a run with no cache: whether it
/// says that an entry allowed nothing, and the way it took.
fn unused_entry(p: &Project) -> (bool, String) {
    let ((code, out, err), way) = p.heki_incrementally(&p.dir.join(".heki_cache"), &["check"]);
    let unused = err.contains("`allow-calls` entry `pkg.helpers.step_*`");
    assert_eq!(code, i32::from(unused), "{out}{err}");
    (unused, way)
}

const OUT_OF_STEPS: &str = "cold (the searches past allowances ran out of steps)";

/// The searches past the allowances of an effect boundary share one budget over the files of a
/// run, past which an allowance refusing a call counts as used: the checks of single files share
/// it too, so a run with a cache reports the same unused allowances.
#[test]
fn the_searches_past_allowances_share_a_budget_over_the_files() {
    let p = scopes_above_a_chain("cache_oracle_bare_budget", 40, 400);
    let (unused, way) = unused_entry(&p);
    assert!(way.starts_with("cold"), "{way}");
    assert!(!unused);
}

/// The budget of the searches past allowances grows and shrinks with the calls of the project,
/// also those no search meets. What a run kept that spent it says nothing about a later one, and
/// neither does what a run kept that would spend it now.
#[test]
fn a_kept_run_follows_the_budget_of_the_searches_past_allowances() {
    // 9,580 steps, and 64 for each of 139 calls.
    let p = scopes_above_a_chain("cache_oracle_bare_budget_moves", 40, 100);
    let calls = |n: usize| {
        let calls = "    helper()\n".repeat(n);
        format!("def helper() -> None:\n    pass\n\n\ndef other() -> None:\n    pass\n{calls}")
    };
    p.write("pkg/other.py", &calls(0));
    let (unused, way) = unused_entry(&p);
    assert!(!unused && way.starts_with("cold"), "{way}");
    for (n, unused_now, way_now) in [
        // 9,536 steps: too few still.
        (10, false, OUT_OF_STEPS),
        (125, true, OUT_OF_STEPS),
        // The run before spent no budget, and its searches still fit.
        (120, true, "warm (1 file "),
        (10, false, OUT_OF_STEPS),
    ] {
        p.write("pkg/other.py", &calls(n));
        let (unused, way) = unused_entry(&p);
        assert!(way.starts_with(way_now), "{n} calls: {way}");
        assert_eq!(unused, unused_now, "{n} calls");
    }
}

/// The files a run checks again share the budget with those it does not: each alone stays within
/// it, and all of them together do not.
#[test]
fn files_checked_again_share_the_budget_with_the_others() {
    // 7,635 steps of 8,256, then 9,580 of 8,896.
    let p = scopes_above_a_chain("cache_oracle_bare_budget_added", 30, 100);
    assert!(unused_entry(&p).0);
    for i in 30..40 {
        p.write(&format!("pkg/scope_{i}.py"), &scope_above_a_chain(i));
    }
    let (unused, way) = unused_entry(&p);
    assert_eq!((unused, &*way), (false, OUT_OF_STEPS));
}

/// A run over part of the project judges no allowance: where their searches spend the budget, it
/// still checks the edited file alone.
#[test]
fn a_run_over_part_of_the_project_keeps_its_analysis_past_the_budget() {
    let p = scopes_above_a_chain("cache_oracle_bare_budget_part", 40, 100);
    p.write("scripts/tool.py", "ONE = 1\n");
    let part = |way_now: &str| {
        let ((code, out, err), way) =
            p.heki_incrementally(&p.dir.join(".heki_cache"), &["check", "pkg"]);
        assert_eq!(code, 0, "{out}{err}");
        assert!(err.contains("`unused-allowances` judged no entry"), "{err}");
        assert!(way.starts_with(way_now), "{way}");
    };
    part("cold (no run");
    for n in 0..2 {
        p.write("pkg/other.py", &format!("ONE = {n}\n"));
        part("warm (1 file ");
    }
    let (unused, _) = unused_entry(&p);
    p.write("pkg/other.py", "ONE = 2\n");
    let (unused_now, way) = unused_entry(&p);
    assert_eq!((unused, unused_now, &*way), (false, false, OUT_OF_STEPS));
}

/// The walks from the importers that the `exclude` of an import contract exempts share a budget
/// over the files of a run too, in proportion to the imports of the project. An entry whose
/// importers it leaves unjudged counts as used, until a run has steps enough for them.
#[test]
fn a_kept_run_follows_the_budget_of_the_exempt_importers() {
    let p = Project::new("cache_oracle_exempt_budget");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"IMP201\"]\n\n[[tool.heki.import-boundaries]]\nname = \"walls\"\nimporters = [\"tests.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\nexclude = [\"tests.*\"]\nunused-allowances = \"error\"\n",
    )
    .write("tests/__init__.py", "");
    // Each of 150 walks passes the 1,000 modules `hub` imports. The budget has 64 steps for each
    // import and each module: too few by some 2,000, until `other` has 100 imports more.
    let hub: String = (0..1000).map(|i| format!("import ext_{i}\n")).collect();
    p.write("hub.py", &hub);
    for i in 0..150 {
        p.write(&format!("tests/t{i}.py"), "import hub\n");
    }
    for (n, unused_now, way_now) in [
        (1, false, "cold (no run"),
        (2, false, OUT_OF_STEPS),
        (100, true, OUT_OF_STEPS),
        (99, true, "warm (1 file "),
        (1, false, OUT_OF_STEPS),
    ] {
        p.write("other.py", &"import math\n".repeat(n));
        let ((code, out, err), way) = p.heki_incrementally(&p.dir.join(".heki_cache"), &["check"]);
        let unused = err.contains("`exclude` entry `tests.*`");
        assert_eq!(code, i32::from(unused), "{out}{err}");
        assert!(way.starts_with(way_now), "{n} imports: {way}");
        assert_eq!(unused, unused_now, "{n} imports");
    }
}

/// Where the budget is not spent, a run after an edit checks the edited file alone. Each check of a
/// file with searches counts its steps once more, until a run from nothing counts them anew.
#[test]
fn a_kept_run_within_the_budget_checks_the_edited_file_alone() {
    // 7,635 steps of 8,256, 298 of them by the search of `scope_0`.
    let p = scopes_above_a_chain("cache_oracle_bare_budget_kept", 30, 100);
    let (unused, way) = unused_entry(&p);
    assert!(unused && way.starts_with("cold"), "{way}");
    for (edit, way_now) in [
        ("pkg/other.py", "warm (1 file "),
        ("pkg/scope_0.py", "warm (1 file "),
        ("pkg/scope_0.py", "warm (1 file "),
        ("pkg/scope_0.py", OUT_OF_STEPS),
        ("pkg/scope_0.py", "warm (1 file "),
    ] {
        let before = std::fs::read_to_string(p.dir.join(edit)).unwrap_or_default();
        p.write(edit, &format!("{before}\n\nONE = {}\n", before.len()));
        let (unused, way) = unused_entry(&p);
        assert!(way.starts_with(way_now), "{edit}: {way}");
        assert!(unused, "{edit}");
    }
}

/// Once the references of a module pass their budget, whether anything hands on a generator is
/// open in every file of the project, and it is known again when they no longer do.
#[test]
fn references_past_their_budget_reach_the_generators_of_other_files() {
    let p = Project::new("cache_oracle_open_references");
    let used = "import asyncio\nfrom contextlib import asynccontextmanager\n\n\nasync def gen():\n    async with asyncio.timeout(1):\n        yield 1\n\n\nmanaged = asynccontextmanager(gen)\n";
    let funcs = 400;
    let mut past = "def register(f):\n    return f\n\n\ndef build(c):\n".to_owned();
    for i in 0..funcs {
        let keyword = if i == 0 { "if" } else { "elif" };
        past += &format!("    {keyword} c == {i}:\n        from pkg.funcs import f{i} as x\n");
    }
    past += "    else:\n        return None\n    y0 = [x]\n";
    for i in 1..funcs {
        past += &format!("    y{i} = [y{}]\n", i - 1);
    }
    past += &format!("    return register(y{})\n", funcs - 1);
    let defined: Vec<String> = (0..funcs)
        .map(|i| format!("def f{i}():\n    return {i}\n"))
        .collect();
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF119\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/funcs.py", &defined.join("\n\n"))
    .write("pkg/used.py", used)
    .write("pkg/handing.py", "ONE = 1\n");
    let (known, _) = reported_files(&p);
    let mut found = Vec::new();
    for text in [&past[..], "ONE = 1\n"] {
        p.write("pkg/handing.py", text);
        let (files, way) = reported_files(&p);
        assert!(way.starts_with("warm"), "{way}");
        found.push(files);
    }
    assert_ne!(found[0], known);
    assert_eq!(found[1], known);
}

/// The allowances only an importer or an exempt writer in another file uses stay used in the runs
/// after an edit elsewhere, also in one that judges the project again and checks no file.
#[test]
fn allowances_used_in_files_not_checked_again_stay_used() {
    let p = Project::new("cache_oracle_shared_marks");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT208\", \"IMP201\"]\n\n[[tool.heki.import-boundaries]]\nname = \"light\"\nimporters = [\"pkg.user\"]\nforbid-imports = [\"json\"]\nallow-imports = [\"pkg.codec.encode\"]\nreach = \"import-time\"\nunused-allowances = \"error\"\n\n[[tool.heki.invalidation]]\nname = \"items\"\ntargets = [\"pkg.store.Store.items\"]\ninvalidators = [\"pkg.store.Store.changed\"]\nallowed-writers = [\"pkg.user.load\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/codec.py",
        "import json\n\n\ndef encode(value: object) -> str:\n    return json.dumps(value)\n",
    )
    .write(
        "pkg/store.py",
        "class Store:\n    def __init__(self) -> None:\n        self.items: list[int] = []\n\n    def changed(self) -> None:\n        pass\n",
    )
    .write(
        "pkg/user.py",
        "from pkg.codec import encode\nfrom pkg.store import Store\n\n\ndef load(store: Store) -> str:\n    store.items = [1]\n    return encode(store.items)\n",
    )
    .write("pkg/other.py", "ONE = 1\n");
    let cache = p.dir.join(".heki_cache");
    let used = || {
        let ((code, out, err), way) = p.heki_incrementally(&cache, &["check"]);
        assert_eq!(code, 0, "{way}: {out}{err}");
        way
    };
    assert!(used().starts_with("cold"));
    for text in [
        "import os\n\nONE = os.sep\n",
        "def one() -> int:\n    return 1\n",
    ] {
        p.write("pkg/other.py", text);
        assert!(used().starts_with("warm"));
    }
    std::fs::remove_file(p.dir.join("pkg/other.py")).unwrap();
    assert!(used().starts_with("warm"));
}

/// A contract that allows the tests is judged on the calls outside them, and no entry naming a
/// test is called unused: both follow the tests that come, go, and change, in files checked again
/// and in the others.
#[test]
fn a_cached_run_beside_tests_a_contract_allows_prints_what_a_run_with_no_cache_prints() {
    let order = "class Order:\n    def __init__(self) -> None:\n        self._status = \"open\"\n\n    def settle(self) -> None:\n        pass\n\n    def refresh(self) -> None:\n        pass\n";
    let desk = "from pkg.order import Order\n\n\ndef handle(order: Order) -> None:\n    order._status = str(order._status)\n    order.settle()\n\n\ndef _close(slip) -> None:\n    slip._note = \"closed\"\n";
    let test = |call: &str| {
        format!(
            "from pkg.desk import _close, handle\nfrom pkg.order import Order\n\n\ndef test_handle(order: Order) -> None:\n    {call}\n"
        )
    };
    let allowed = "[\"pkg.owner.*\", \"tests.test_desk.test_handle\", \"<tests>\"]\nunused-allowances = \"warning\"\n";
    let owned = "name = \"orders\"\nunresolved = \"report\"\ntargets";
    let contracts = format!(
        "\n[[tool.heki.write-owners]]\n{owned} = [\"pkg.order.Order._*\"]\nallowed-writers = {allowed}\n[[tool.heki.read-owners]]\n{owned} = [\"pkg.order.Order._*\"]\nallowed-readers = {allowed}\n[[tool.heki.call-owners]]\n{owned} = [\"pkg.order.Order.settle\"]\nallowed-callers = {allowed}\n[[tool.heki.invalidation]]\nname = \"announced\"\ntargets = [\"pkg.order.Order._status\"]\ninvalidators = [\"pkg.order.Order.refresh\"]\nallowed-writers = {allowed}"
    );
    let config = CONFIG.replace("\"MUT204\"", "\"MUT204\", \"MUT208\"") + &contracts;
    let owner = "from pkg.desk import handle\nfrom pkg.order import Order\n\n\ndef own(order: Order) -> None:\n    handle(order)\n    order.refresh()\n";
    let p = project("cache_oracle_tests_allowed");
    p.write("pyproject.toml", &config)
        .write("pkg/order.py", order)
        .write("pkg/desk.py", desk)
        .write("tests/__init__.py", "")
        .write("tests/test_desk.py", &test("handle(order)"));
    let steps = [
        step(
            "a file no contract is about changes",
            vec![write("pkg/leaf_3.py", "THREE = 3\n")],
            Way::Warm(&["pkg/leaf_3.py"]),
        ),
        step(
            "an owner calls the code the test calls",
            vec![write("pkg/owner.py", owner)],
            Way::Warm(&["pkg/owner.py"]),
        ),
        step(
            "the test hands the order to a private function that stores an attribute of its own",
            vec![write("tests/test_desk.py", test("_close(order)"))],
            Way::Warm(&["tests/test_desk.py"]),
        ),
        step(
            "the code outside the tests stores it too",
            vec![write(
                "pkg/order.py",
                format!("{order}\n    def note(self) -> None:\n        self._note = \"\"\n"),
            )],
            Way::Warm(&["pkg/order.py"]),
        ),
        step(
            "the test an entry names is gone",
            vec![Edit::Remove("tests/test_desk.py")],
            Way::Warm(&[]),
        ),
        step(
            "it is back, beside a caller outside the owners",
            vec![
                write("tests/test_desk.py", test("handle(order)")),
                write("pkg/other.py", owner.replace("    order.refresh()\n", "")),
            ],
            Way::Warm(&["tests/test_desk.py", "pkg/other.py"]),
        ),
    ];
    run_steps(&p, &steps);
}

/// The value a `cached_property` keeps is a write of a wildcard target by its getter, and an entry
/// that allows only its reader is used by it: both follow the decorator and the readers in other
/// files, as does a new `__dict__` key written on an object whose class only a caller knows.
#[test]
fn a_cached_run_judges_what_a_wildcard_names_as_a_run_with_no_cache_does() {
    let contract = "\n[[tool.heki.write-owners]]\nname = \"state\"\ntargets = [{ classes = \"pkg.shape.Shape\", attributes = \"*\" }]\nallowed-writers = [\"pkg.draw.area\"]\nunresolved = \"report\"\nunused-allowances = \"warning\"\n";
    let shape = |decorator: &str| {
        format!(
            "from functools import cached_property\n\n\nclass Shape:\n    @{decorator}\n    def size(self) -> int:\n        return 1\n"
        )
    };
    let draw =
        "from pkg.shape import Shape\n\n\ndef area(shape: Shape) -> int:\n    return shape.size\n";
    let mark = "def mark(obj):\n    obj.__dict__[\"added\"] = 1\n";
    let p = project("cache_oracle_wildcard");
    p.write("pyproject.toml", &(CONFIG.to_owned() + contract))
        .write("pkg/shape.py", &shape("property"))
        .write("pkg/draw.py", draw)
        .write("pkg/mark.py", mark);
    let steps = [
        step(
            "the property keeps its value, read by the allowed function alone",
            vec![write("pkg/shape.py", shape("cached_property"))],
            Way::Warm(&["pkg/shape.py"]),
        ),
        step(
            "another function reads it",
            vec![write("pkg/show.py", draw.replace("area", "show"))],
            Way::Warm(&["pkg/show.py"]),
        ),
        step(
            "the definition moves",
            vec![write(
                "pkg/shape.py",
                format!("# moved\n{}", shape("cached_property")),
            )],
            Way::Warm(&["pkg/shape.py"]),
        ),
        step(
            "the one caller of the store hands it an object of another class",
            vec![write(
                "pkg/show.py",
                "from pkg.config import Config\nfrom pkg.mark import mark\n\n\ndef show() -> None:\n    mark(Config())\n",
            )],
            Way::Warm(&["pkg/show.py"]),
        ),
        step(
            "the property computes its value again",
            vec![write("pkg/shape.py", shape("property"))],
            Way::Warm(&["pkg/shape.py"]),
        ),
    ];
    run_steps(&p, &steps);
}
