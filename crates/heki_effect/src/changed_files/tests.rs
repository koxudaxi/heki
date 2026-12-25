//! Files put in place together leave the index and the declarations a build of the whole project
//! gives, whatever they declare of each other.

use super::*;
use crate::tests::{Built, build, input};
use crate::{OptInFacts, UnreadModule, summarize_project_with_reads};
use std::collections::BTreeSet;
use std::sync::LazyLock;

static KB: LazyLock<EffectiveEcosystemKb> = LazyLock::new(crate::tests::kb);

/// A state of the project: the text of each file, `None` for one that does not parse.
type State = BTreeMap<&'static str, Option<String>>;

const BASE: &str = "class Base:
    rows: dict[str, int] = {}

    def __init__(self) -> None:
        self.seen = {}

    def pull(self) -> int:
        self.seen[1] = 1
        return 1


def made() -> Base:
    return Base()
";

const WAITING: &str = "import time


class Base:
    def __init__(self) -> None:
        self.seen = []

    def fetch(self) -> int:
        time.sleep(1)
        return 1


def made() -> Base:
    return Base()
";

const DERIVED: &str = "from pkg.base import Base, made


class Derived(Base):
    def __init__(self) -> None:
        super().__init__()
        self.held = made()

    def push(self) -> int:
        return self.pull()


POOL = Derived()
";

const DRIVE: &str = "from pkg import derived


async def drive() -> int:
    derived.POOL.held.seen.clear()
    return derived.POOL.push()


class Last(derived.Derived):
    pass
";

fn states() -> Vec<(&'static str, State)> {
    let state = |files: &[(&'static str, &str)]| -> State {
        let always = [("pkg/__init__.py", ""), ("pkg/drive.py", DRIVE)];
        (always.iter().chain(files))
            .map(|(rel, text)| (*rel, Some((*text).to_owned())))
            .collect()
    };
    let fetching = DERIVED.replace("self.pull()", "self.fetch()");
    let of_root = |text: &str| text.replace("pkg.base", "pkg.root");
    let own = DERIVED.replace("return self.pull()", "return 2").replace(
        "POOL =",
        "    def pull(self) -> int:\n        return 3\n\n\nPOOL: Base =",
    );
    let moved = |text: &str| format!("# a note\n\n{text}");
    let hierarchy_turned = "from pkg.derived import Derived\n\n\nclass Base(Derived):\n    pass\n\n\ndef made() -> Derived:\n    return Base()\n";
    let turned =
        "class Derived:\n    def push(self) -> int:\n        return 1\n\n\nPOOL = Derived()\n";
    let stub = "class Base:\n    def pull(self) -> str: ...\n\ndef made() -> Base: ...\n";
    let mut unparsed = state(&[("pkg/base.py", WAITING)]);
    unparsed.insert("pkg/derived.py", None);
    vec![
        ("the user alone", state(&[])),
        (
            "a class and its subclass",
            state(&[("pkg/base.py", BASE), ("pkg/derived.py", DERIVED)]),
        ),
        (
            "both moved in their texts",
            state(&[
                ("pkg/base.py", &moved(BASE)),
                ("pkg/derived.py", &moved(DERIVED)),
            ]),
        ),
        (
            "a waiting method of another name",
            state(&[("pkg/base.py", WAITING), ("pkg/derived.py", &fetching)]),
        ),
        (
            "a method the subclass defines itself",
            state(&[("pkg/base.py", WAITING), ("pkg/derived.py", &own)]),
        ),
        (
            "the class in a module of another name",
            state(&[
                ("pkg/root.py", WAITING),
                ("pkg/derived.py", &of_root(&fetching)),
            ]),
        ),
        (
            "the texts of both swapped",
            state(&[
                ("pkg/root.py", &of_root(&fetching)),
                ("pkg/derived.py", WAITING),
            ]),
        ),
        ("a subclass that does not parse", unparsed),
        (
            "the class in a package of its module's name",
            state(&[
                (
                    "pkg/base/__init__.py",
                    "from pkg.base.core import Base, made\n",
                ),
                ("pkg/base/core.py", BASE),
                ("pkg/derived.py", DERIVED),
            ]),
        ),
        (
            "a stub beside the module",
            state(&[
                ("pkg/base.py", BASE),
                ("pkg/base.pyi", stub),
                ("pkg/derived.py", DERIVED),
            ]),
        ),
        (
            "the stub alone",
            state(&[("pkg/base.pyi", stub), ("pkg/derived.py", DERIVED)]),
        ),
        (
            "a package beside the module of its name",
            state(&[
                ("pkg/base.py", BASE),
                ("pkg/base/__init__.py", &format!("{WAITING}\n\nmade()\n")),
                ("pkg/derived.py", DERIVED),
            ]),
        ),
        (
            "the hierarchy turned round",
            state(&[
                ("pkg/base.py", hierarchy_turned),
                ("pkg/derived.py", turned),
            ]),
        ),
        (
            "a directory of modules without its file",
            state(&[
                ("pkg/base/core.py", BASE),
                (
                    "pkg/derived.py",
                    &DERIVED.replace("pkg.base", "pkg.base.core"),
                ),
            ]),
        ),
    ]
}

fn unread(rel: &str) -> UnreadModule {
    let (module_name, is_package) = crate::module_name_for_path(Path::new(rel)).unwrap();
    UnreadModule {
        path: rel.into(),
        module_name,
        is_package,
    }
}

/// The index and the declarations of a build of `state` from nothing.
fn loaded(state: &State) -> (ProjectIndex, DeclPasses) {
    let texts = (state.iter()).filter_map(|(rel, text)| Some(build(rel, text.as_ref()?)));
    let unread: Vec<UnreadModule> = (state.iter())
        .filter(|(_, text)| text.is_none())
        .map(|(rel, _)| unread(rel))
        .collect();
    let (files, decls) = summarize_project_with_reads(
        texts.collect(),
        input,
        &unread,
        &KB,
        None,
        None,
        OptInFacts::ALL,
    );
    (ProjectIndex::build_with(files, None), decls)
}

/// What a change to a file leaves of it.
enum Left {
    Text(Box<Built>),
    Unread(UnreadModule),
    Gone,
}

/// Take `index` and `decls` to `to`: the files of `queue` together, then in turn all files whose
/// summaries read what that changed.
fn follow(
    index: &mut ProjectIndex,
    decls: &mut DeclPasses,
    to: &State,
    mut queue: BTreeSet<&'static str>,
) {
    while !queue.is_empty() {
        let left: Vec<(&Path, Left)> = (queue.iter())
            .map(|rel| {
                let left = match to.get(rel) {
                    Some(Some(text)) => Left::Text(Box::new(build(rel, text))),
                    Some(None) => Left::Unread(unread(rel)),
                    None => Left::Gone,
                };
                (Path::new(*rel), left)
            })
            .collect();
        let files: Vec<(&Path, FileNow<'_, ModuleInput<'_>>)> = (left.iter())
            .map(|(path, left)| {
                let now = match left {
                    Left::Text(built) => FileNow::Text(input(built)),
                    Left::Unread(module) => FileNow::Unread(module),
                    Left::Gone => FileNow::Gone,
                };
                (*path, now)
            })
            .collect();
        let now = index.redeclare(&files, &KB, None, decls);
        let paths = files.iter().map(|(path, _)| path.to_path_buf());
        index.update_files(paths.zip(now.files).collect());
        queue = (to.keys().copied())
            .filter(|rel| !queue.contains(rel))
            .filter(|rel| (index.files[Path::new(rel)].decl_reads).intersects(&now.changed))
            .collect();
    }
}

fn assert_built(index: &ProjectIndex, decls: &DeclPasses, to: &State, step: &str) {
    let (built, built_decls) = loaded(to);
    assert!(decls.derived() == built_decls.derived(), "{step}: indexes");
    let paths = |index: &ProjectIndex| index.files.keys().cloned().collect::<BTreeSet<_>>();
    assert_eq!(paths(index), paths(&built), "{step}");
    let definers = |index: &ProjectIndex| {
        BTreeMap::from_iter(index.func_files.iter().map(|(k, v)| (k.clone(), v.clone())))
    };
    assert_eq!(definers(index), definers(&built), "{step}");
    let callers = |index: &ProjectIndex| {
        BTreeMap::from_iter(
            index
                .reverse_call_graph
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        )
    };
    assert_eq!(callers(index), callers(&built), "{step}");
    assert_eq!(index.param_capacities, built.param_capacities, "{step}");
    for (path, file) in &built.files {
        let held = &index.files[path];
        assert_eq!(held, file, "{step}: {}", path.display());
        let name = &file.module_name;
        assert_eq!(
            decls.structural_of(name),
            built_decls.structural_of(name),
            "{step}: {name}"
        );
        assert_eq!(
            decls.completed().module(name),
            built_decls.completed().module(name),
            "{step}: {name}"
        );
    }
}

fn differing(from: &State, to: &State) -> BTreeSet<&'static str> {
    (from.keys().chain(to.keys()).copied())
        .filter(|rel| from.get(rel) != to.get(rel))
        .collect()
}

#[test]
fn files_changed_together_leave_what_a_build_of_the_project_gives() {
    let states = states();
    for (before, from) in &states {
        for (after, to) in &states {
            let (mut index, mut decls) = loaded(from);
            follow(&mut index, &mut decls, to, differing(from, to));
            assert_built(&index, &decls, to, &format!("{before}, then {after}"));
        }
    }
}

/// The same edits with their files taken one after another end in the same state.
#[test]
fn files_changed_one_after_another_leave_the_same() {
    let states = states();
    for ((before, from), (after, to)) in states.iter().zip(states.iter().skip(1)) {
        let (mut index, mut decls) = loaded(from);
        let mut now = from.clone();
        for rel in differing(from, to) {
            match to.get(rel) {
                Some(text) => now.insert(rel, text.clone()),
                None => now.remove(rel),
            };
            follow(&mut index, &mut decls, &now, BTreeSet::from([rel]));
        }
        assert_built(&index, &decls, to, &format!("{before}, then {after}"));
    }
}

/// Files whose texts did not change, put in place again, change nothing.
#[test]
fn files_put_in_place_again_change_nothing() {
    let states = states();
    let (_, state) = &states[1];
    let (index, mut decls) = loaded(state);
    let built: Vec<Built> = (state.iter())
        .map(|(rel, text)| build(rel, text.as_ref().unwrap()))
        .collect();
    let files: Vec<(&Path, FileNow<'_, ModuleInput<'_>>)> = (built.iter())
        .map(|built| (built.path.as_path(), FileNow::Text(input(built))))
        .collect();
    let now = index.redeclare(&files, &KB, None, &mut decls);
    assert!(now.changed.is_empty());
    assert!(!now.restructured);
    let local = |file: &FileSummary| (file.decls.clone(), file.local_functions.clone());
    for summary in now.files.iter().flatten() {
        assert_eq!(local(summary), local(&index.files[&summary.path]));
    }
}
