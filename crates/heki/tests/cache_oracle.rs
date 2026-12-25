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
        Edit::Bytes(rel, bytes) => std::fs::write(p.dir.join(rel), bytes).unwrap(),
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
    // Without `--heuristic`, the heuristic reports of exact rules are withheld. The project
    // configures heki, so the run does not count them
    // (`a_cached_run_counts_the_withheld_reports_of_each_edit` checks the count).
    let exact = ["check", "--fail-on", "warning"];
    let (first, way) = p.heki_incrementally(&cache, &check);
    assert!(way.starts_with("cold"), "{way}");
    assert!(first.1.contains("EFF101"), "{first:?}");
    let (first, _) = p.heki_incrementally(&cache, &exact);
    assert!(!first.2.contains("Not shown:"), "{first:?}");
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
                    vec![write(link, sleeping)],
                    Way::Warm(&["caller.py"]),
                ),
                step(
                    "an edit through a new link that leaves the file broken",
                    vec![Edit::Link("zlink.py", file), write("zlink.py", "def (:\n")],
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
/// run analyzes the whole project: the module patching `builtins` is read by no other module,
/// and its removal has every file trust builtin names again.
#[test]
fn a_refresh_past_the_limit_analyzes_the_whole_project() {
    let p = project("cache_oracle_refresh_limit");
    p.write("pkg/compat.py", "import builtins\n\nbuiltins.len = len\n");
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
    std::fs::remove_file(p.dir.join("pkg/compat.py")).unwrap();
    let (code, out, err) = run("2");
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

/// On a project with no heki configuration, a run counts the heuristic reports it withholds:
/// after each edit, the cached run prints the count a run with no cache prints.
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

/// The result a cache keeps stands while the files left out that the analysis asked for are there
/// or not as they were: a file an import names that was created since is told.
#[test]
fn a_cached_run_names_an_imported_file_left_out_since() {
    let p = Project::new("cache_oracle_left_out");
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"w\"\nimporters = [\"c.a\"]\nforbid-imports = [\"json\"]\n",
    )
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
    assert!(
        way.starts_with("warm (") && err.contains(said),
        "{way}: {err}"
    );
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

/// The kept analysis stands when a module left out comes or goes, and only the files whose checks
/// asked for it are checked again, once a run took a change: one from nothing does not say what each
/// check asked.
#[test]
fn a_module_left_out_that_comes_or_goes_checks_its_importers_again() {
    let p = Project::new("cache_oracle_left_out_moves");
    p.write(
        "heki.toml",
        "[lint]\nunmatched-contract-entries = \"ignore\"\n\n[[import-boundaries]]\nname = \"w\"\nlayers = [\"**.api\", \"low\"]\n",
    )
    .write(".hekiignore", "api.py\n")
    .write("pkg/__init__.py", "")
    .write("pkg/sub/__init__.py", "")
    .write("other.py", "from pkg import sub\n");
    let cache = p.dir.join(".heki_cache");
    let mut again = "warm (4 files analyzed again, ";
    for package in ["pkg", "pkg.sub", "pkg.bare"] {
        let import = format!("from {package} import api\n");
        p.write("low.py", &import);
        let ((code, out, err), _) = p.heki_incrementally(&cache, &["check"]);
        assert_eq!(code, 0, "{import}{out}{err}");
        let api = format!("{}/api.py", package.replace('.', "/"));
        p.write(&api, "");
        let ((code, out, err), way) = p.heki_incrementally(&cache, &["check"]);
        assert!(way.starts_with(again), "{import}{way}");
        assert!(code == 1 && out.contains(".api`"), "{import}{out}{err}");
        again = "warm (1 file analyzed again, ";
        std::fs::remove_file(p.dir.join(&api)).unwrap();
        let ((code, out, err), way) = p.heki_incrementally(&cache, &["check"]);
        assert!(way.starts_with(again), "{import}{way}");
        assert_eq!(code, 0, "{import}{out}{err}");
    }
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
