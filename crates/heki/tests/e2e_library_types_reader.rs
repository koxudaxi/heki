//! The declaration reader through `heki dump-library-types`: the rows of each kind it gives for
//! small stub trees, in the grammar of `scripts/build_typeshed_kb.py` (which
//! `tests/library_types/differential.py` holds it to, on typeshed and on
//! `tests/library_types/fixtures/`), and the declarations it reads no row from.

mod common;

use common::Project;

const VERSIONS: &str = "builtins: 3.0-\ntyping: 3.0-\nm: 3.0-\n";
const BUILTINS: &str = "\
from typing import Generic, TypeVar
_T = TypeVar(\"_T\")
class object: ...
class int: ...
class str: ...
class slice: ...
class list(Generic[_T]):
    def pop(self) -> _T: ...
";
const TYPING: &str =
    "class _SpecialForm: ...\nGeneric: _SpecialForm\ndef TypeVar(name: str) -> object: ...\n";

/// A standard-library tree of `builtins`, `typing` and the module `m` with `source`.
fn stdlib_tree(name: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write("stdlib/VERSIONS", VERSIONS)
        .write("stdlib/builtins.pyi", BUILTINS)
        .write("stdlib/typing.pyi", TYPING)
        .write("stdlib/m.pyi", source);
    p
}

fn dump_stdlib(p: &Project) -> (Vec<String>, String) {
    let (code, out, err) = p.heki(&["dump-library-types", "stdlib", "--stdlib"]);
    assert_eq!(code, 0, "{err}");
    (out.lines().map(str::to_owned).collect(), err)
}

fn rows_of<'a>(rows: &'a [String], name: &str) -> Vec<&'a str> {
    (rows.iter())
        .filter(|r| {
            r.split('\t')
                .nth(1)
                .is_some_and(|n| n == name || n.starts_with(&format!("{name}.")))
        })
        .map(String::as_str)
        .collect()
}

#[test]
fn the_fixture_tree_gives_a_row_of_each_kind() {
    let fixture = common::repo_root().join("tests/library_types/fixtures/rows");
    let (code, out, err) = Project::new("reader_fixture").heki(&[
        "dump-library-types",
        fixture.to_str().unwrap(),
        "--stdlib",
    ]);
    assert_eq!((code, err.as_str()), (0, ""));
    let rows: Vec<&str> = out.lines().collect();
    for row in [
        "A\tm._impl.Base\tm.Base",
        "A\tm.helper\tm._impl.helper",
        "C\tm.Pair\tbuiltins.dict[~0, ~1]",
        "F\tbuiltins.list.__getitem__\tm\ti:~0\ts:builtins.list[~0]",
        "F\tm.Child.make\tc\tSelf",
        "F\tm.load\tf\tm.Base",
        "F\tm.find\tf\tm.Base",
        "P\tbuiltins.dict.get\tm\tkey\tdefault\t/",
        "P\tm.Child.lookup\tm\t__key\t/",
        "R\tm.Child.name\tbuiltins.str",
        "R\tm.Child.label\tbuiltins.str",
        "V\tm.handler\tcollections.abc.Callable[..., builtins.str]",
        "V\tm.out\tm.Base",
    ] {
        assert!(rows.contains(&row), "{row}\n{out}");
    }
    // A module removed before the oldest supported Python is not read.
    assert!(!out.contains("gone."), "{out}");
    let mut sorted = rows.clone();
    sorted.sort_unstable();
    assert_eq!(rows, sorted);
}

/// What the stubs leave open, what runs when a module is imported, and what only a call
/// decides give no row: a class with a base computed at run time has no `C` row, a name a
/// module `__getattr__` serves has none, and a result naming no class is no `F` row.
#[test]
fn declarations_read_without_running_give_no_guess() {
    let p = stdlib_tree(
        "reader_no_guess",
        "\
from typing import Any
def make_base() -> type: ...
class Computed(make_base()):
    def run(self) -> int: ...
def __getattr__(name: str) -> Any: ...
def unknown() -> Missing: ...
def anything() -> Any: ...
def nothing() -> None: ...
",
    );
    let (rows, _) = dump_stdlib(&p);
    let m = rows_of(&rows, "m");
    assert!(!m.iter().any(|r| r.starts_with("C\tm.Computed")), "{m:?}");
    assert!(m.contains(&"F\tm.Computed.run\tm\tbuiltins.int"), "{m:?}");
    for name in [
        "m.unknown",
        "m.anything",
        "m.nothing",
        "m.__getattr__",
        "m.make_base",
    ] {
        assert!(
            !m.iter().any(|r| r.starts_with(&format!("F\t{name}\t"))),
            "{name}: {m:?}"
        );
    }
    assert!(
        !m.iter()
            .any(|r| r.contains("m.missing") || r.contains("m.Missing")),
        "{m:?}"
    );
}

/// A PEP 695 class's own parameters are no type variable of the module: what they type gives
/// no row, and a string annotation is read as the annotation it spells.
#[test]
fn pep_695_parameters_and_string_annotations() {
    let p = stdlib_tree(
        "reader_pep695",
        "\
class Item: ...
class Box[T]:
    def get(self) -> T: ...
    def item(self) -> \"Item\": ...
    def items(self) -> \"list[Item]\": ...
    def broken(self) -> \"list[\": ...
type Alias = Item
def alias() -> Alias: ...
",
    );
    let (rows, err) = dump_stdlib(&p);
    assert_eq!(err, "");
    let m = rows_of(&rows, "m");
    assert!(m.contains(&"F\tm.Box.item\tm\tm.Item"), "{m:?}");
    assert!(
        m.contains(&"F\tm.Box.items\tm\tbuiltins.list[m.Item]"),
        "{m:?}"
    );
    for name in ["m.Box.get", "m.Box.broken", "m.alias"] {
        assert!(
            !m.iter().any(|r| r.starts_with(&format!("F\t{name}\t"))),
            "{name}: {m:?}"
        );
    }
}

/// A module that does not parse gives no rows and a note; the others are read.
#[test]
fn a_stub_with_a_syntax_error_gives_no_rows_and_a_note() {
    let p = stdlib_tree("reader_syntax", "def fine() -> int: ...\n");
    p.write(
        "stdlib/VERSIONS",
        "builtins: 3.0-\ntyping: 3.0-\nm: 3.0-\nbad: 3.0-\n",
    )
    .write("stdlib/bad.pyi", "def broken(:\nclass Lost: ...\n");
    let (rows, err) = dump_stdlib(&p);
    assert!(
        rows.contains(&"F\tm.fine\tf\tbuiltins.int".to_owned()),
        "{rows:?}"
    );
    assert!(rows_of(&rows, "bad").is_empty(), "{rows:?}");
    assert!(
        err.contains("syntax error") && err.contains("`bad`"),
        "{err}"
    );
}

/// The bundled namespaces are read from typeshed's `stubs/<distribution>/` beside `stdlib/`:
/// only rows under them are printed, a distribution's other top-level modules are not read,
/// and a standard-library class a library re-exports keeps the standard library's spelling.
#[test]
fn bundled_namespaces_are_read_beside_the_standard_library() {
    let p = stdlib_tree("reader_bundled", "class Thing: ...\nclass _Hidden: ...\n");
    p.write(
        "stubs/python-dateutil/dateutil/parser.pyi",
        "\
from m import Thing as Thing
from datetime import datetime
from extra import Other
def parse(text: str) -> Thing: ...
def other() -> Other: ...
",
    )
    .write("stubs/python-dateutil/dateutil/__init__.pyi", "")
    .write("stubs/python-dateutil/extra.pyi", "class Other: ...\n");
    let (code, out, err) = p.heki(&["dump-library-types", "stubs"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "A\tdateutil.parser.Thing\tm.Thing\nF\tdateutil.parser.parse\tf\tm.Thing\nP\tdateutil.parser.other\tf\nP\tdateutil.parser.parse\tf\ttext\n"
    );
}

#[test]
fn a_directory_without_versions_is_an_error() {
    let p = Project::new("reader_no_versions");
    let (code, out, err) = p.heki(&["dump-library-types", "missing", "--stdlib"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("VERSIONS"), "{err}");
}

/// A tree with every kind of declaration the reader handles: the rows are the ones the script
/// gives for it (`tests/library_types/expected/wide.rows`, which `differential.py` also holds
/// the reader to).
#[test]
fn the_wide_tree_gives_the_scripts_rows() {
    let p = Project::new("reader_wide");
    let tree = common::repo_root().join("tests/library_types/fixtures/wide");
    let (code, out, err) = p.heki(&[
        "dump-library-types",
        tree.to_str().expect("utf-8"),
        "--stdlib",
    ]);
    assert_eq!((code, err.as_str()), (0, ""));
    let expected = common::repo_file("tests/library_types/expected/wide.rows");
    let sorted = |text: &str| {
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };
    assert_eq!(sorted(&out), sorted(&expected));
}

#[test]
fn a_file_that_is_not_text_gives_no_rows_and_a_note() {
    let p = stdlib_tree("reader_not_text", "class Thing: ...\n");
    let bytes = p.dir.join("stdlib").join("bad.pyi");
    std::fs::write(&bytes, [0xff, 0xfe, 0x00]).expect("write");
    p.write(
        "stdlib/VERSIONS",
        "builtins: 3.0-\ntyping: 3.0-\nm: 3.0-\nbad: 3.0-\n",
    );
    let (rows, notes) = dump_stdlib(&p);
    assert!(rows.iter().all(|r| !r.contains("bad.")), "{rows:?}");
    assert!(notes.contains("no rows for `bad`"), "{notes}");
}

#[test]
fn a_bundled_module_replaces_the_standard_library_module_of_its_name() {
    let p = stdlib_tree("reader_bundled_replaces", "class Thing: ...\n");
    p.write("stdlib/dateutil.pyi", "def old() -> int: ...\n")
        .write(
            "stdlib/VERSIONS",
            "builtins: 3.0-\ntyping: 3.0-\nm: 3.0-\ndateutil: 3.0-\n",
        )
        .write(
            "stubs/python-dateutil/dateutil/__init__.pyi",
            "def new() -> int: ...\n",
        );
    let (code, out, err) = p.heki(&["dump-library-types", "stubs"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(
        out.contains("dateutil.new") && !out.contains("dateutil.old"),
        "{out}"
    );
}

/// A class re-exported down a chain of 40 modules, the one `i` re-exports away from `m` named
/// `r{100 - i}`: the far end sorts first, so the first walk meets no re-export already
/// followed. The spellings within `MAX_REEXPORT_DEPTH` (32) name it, the ones past it name
/// nothing.
#[test]
fn a_re_export_chain_past_the_limit_names_nothing() {
    let p = stdlib_tree("reader_chain", "class X: ...\n");
    let mut versions = String::from(VERSIONS);
    let mut previous = "m".to_owned();
    for i in 1..=40 {
        let module = format!("r{}", 100 - i);
        versions.push_str(&format!("{module}: 3.0-\n"));
        p.write(
            &format!("stdlib/{module}.pyi"),
            &format!("from {previous} import X as X\n"),
        );
        previous = module;
    }
    p.write(
        "stdlib/user.pyi",
        "from r60 import X\nfrom r90 import X as Near\ndef far() -> X: ...\ndef near() -> Near: ...\n",
    );
    p.write("stdlib/VERSIONS", &format!("{versions}user: 3.0-\n"));
    let (rows, _) = dump_stdlib(&p);
    assert!(
        rows.contains(&"F\tuser.near\tf\tm.X".to_owned()),
        "{rows:?}"
    );
    assert!(
        rows.iter().all(|r| !r.starts_with("F\tuser.far")),
        "{rows:?}"
    );
}

/// A bundled module that replaces a standard-library one but does not parse: a note, and no
/// rows under its name, the standard library's included.
#[test]
fn a_bundled_module_that_does_not_parse_still_replaces_the_standard_library_one() {
    let p = stdlib_tree("reader_bundled_unparsed", "class Thing: ...\n");
    p.write("stdlib/dateutil.pyi", "def old() -> int: ...\n")
        .write(
            "stdlib/VERSIONS",
            "builtins: 3.0-\ntyping: 3.0-\nm: 3.0-\ndateutil: 3.0-\n",
        )
        .write("stubs/python-dateutil/dateutil/__init__.pyi", "def new(:\n");
    let (code, out, err) = p.heki(&["dump-library-types", "stubs"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("syntax error") && err.contains("`dateutil`"),
        "{err}"
    );
    assert!(!out.contains("dateutil."), "{out}");
}

/// `pkg/__init__.pyi` beside `pkg.pyi`: the package is the module, as Python imports it, and
/// the module file gives no rows.
#[test]
fn a_package_shadows_a_module_file_of_its_name() {
    let p = stdlib_tree("reader_package_over_module", "class Thing: ...\n");
    p.write("stdlib/pkg/__init__.pyi", "def old() -> int: ...\n")
        .write("stdlib/pkg.pyi", "def new() -> int: ...\n")
        .write("stdlib/VERSIONS", &format!("{VERSIONS}pkg: 3.0-\n"));
    let (rows, _) = dump_stdlib(&p);
    assert!(
        rows.contains(&"F\tpkg.old\tf\tbuiltins.int".to_owned()),
        "{rows:?}"
    );
    assert!(rows.iter().all(|r| !r.contains("pkg.new")), "{rows:?}");
}

const SIX: &str = "\
import uuid
from collections.abc import Iterator
from typing import AnyStr, Generic, NotInTyping
from _typeshed import Incomplete, StrPath
from dateutil.tz import tzutc

class Box(Generic[AnyStr]):
    def get(self) -> AnyStr: ...

class Id(uuid.UUID): ...
class Ints(list[int]): ...

def path() -> StrPath: ...
def numbers() -> Iterator[int]: ...
def unknown() -> Incomplete: ...
def missing() -> NotInTyping: ...
def zone() -> tzutc: ...
";

/// The library's own names of a type variable and a class, shadowing the standard library's.
const SIX_LOCAL: &str = "\
from typing import TypeVar

AnyStr = TypeVar(\"AnyStr\")

class StrPath: ...

def path() -> StrPath: ...
def same(x: AnyStr) -> AnyStr: ...
";

/// `--skeletons` reads each bundled namespace on its own with no `stdlib/` beside it: the
/// names its stubs take from the standard library resolve through the embedded skeletons as
/// they do with typeshed's `stdlib/` beside (`tests/library_types/differential.py` compares
/// the two modes on typeshed): a type variable, a type alias, a re-export through a star
/// import, a class with no `C` row of its own (`uuid.UUID`), the bases past a builtin class,
/// and a star import of a standard-library module.
#[test]
fn a_namespace_read_alone_resolves_the_standard_library_through_the_skeletons() {
    let p = Project::new("reader_skeletons");
    p.write("stubs/six/six/__init__.pyi", SIX)
        .write("stubs/six/six/local.pyi", SIX_LOCAL)
        .write("stubs/six/six/moves/queue.pyi", "from queue import *\n")
        .write("stubs/six/six/broken.pyi", "def broken(:\n");
    let (code, out, err) = p.heki(&["dump-library-types", "stubs", "--skeletons"]);
    assert_eq!(code, 0, "{err}");
    // The note names the file as the platform writes paths (`six\broken.pyi` on Windows).
    let err = err.replace('\\', "/");
    assert!(
        err.contains("six/broken.pyi: syntax error") && err.contains("no rows for `six.broken`"),
        "{err}"
    );
    let rows: Vec<String> = out.lines().map(str::to_owned).collect();
    assert_eq!(
        rows_of(&rows, "six.Box"),
        ["F\tsix.Box.get\tm\t~0", "P\tsix.Box.get\tm"]
    );
    assert_eq!(rows_of(&rows, "six.Id"), ["C\tsix.Id\tuuid.UUID"]);
    assert_eq!(
        rows_of(&rows, "six.Ints"),
        [
            "C\tsix.Ints\tbuiltins.list[builtins.int]\ttyping.MutableSequence[builtins.int]\t\
          typing.Sequence[builtins.int]\ttyping.Reversible[builtins.int]\t\
          typing.Iterable[builtins.int]\ttyping.Collection[builtins.int]\ttyping.Container[?]"
        ]
    );
    for row in [
        "F\tsix.path\tf\tbuiltins.str|os.PathLike[builtins.str]",
        "F\tsix.numbers\tf\ttyping.Iterator[builtins.int]",
        "A\tsix.moves.queue.Queue\tqueue.Queue",
        "F\tsix.local.path\tf\tsix.local.StrPath",
        "P\tsix.local.same\tf\tx",
    ] {
        assert!(rows.contains(&row.to_owned()), "{row}\n{out}");
    }
    // `Incomplete` is open, `NotInTyping` names nothing, and the library's own `AnyStr` is the
    // function's type variable: no result.
    for function in ["six.unknown", "six.missing", "six.local.same"] {
        let result = format!("F\t{function}\t");
        assert!(
            rows.iter().all(|r| !r.starts_with(&result)),
            "{function}\n{out}"
        );
    }
    assert!(rows_of(&rows, "six.broken").is_empty(), "{out}");
}

/// A namespace read alone takes another bundled namespace from that namespace's embedded
/// skeleton, never from the files read in the same run: each namespace's rows depend only on
/// its own files and on the embedded rows of what it names.
#[test]
fn a_namespace_read_alone_takes_another_namespace_from_its_skeleton() {
    let p = Project::new("reader_skeletons_other_namespace");
    p.write("stubs/six/six/__init__.pyi", SIX).write(
        "stubs/python-dateutil/dateutil/tz/__init__.pyi",
        "class tzutc(int): ...\n",
    );
    let (code, out, err) = p.heki(&["dump-library-types", "stubs", "--skeletons"]);
    assert_eq!((code, err.as_str()), (0, ""));
    let rows: Vec<String> = out.lines().map(str::to_owned).collect();
    assert_eq!(
        rows_of(&rows, "dateutil"),
        ["C\tdateutil.tz.tzutc\tbuiltins.int"]
    );
    assert!(
        rows.contains(&"F\tsix.zone\tf\tdateutil.tz.tz.tzutc".to_owned()),
        "{out}"
    );
}

/// A class's `M` row names the metaclass a definition of it names (one in any version branch),
/// or the metaclass of a protocol for a class with `Protocol` among its bases. A metaclass the
/// reader cannot resolve, and a class made by its bases' metaclass, give none.
#[test]
fn a_metaclass_row_names_the_metaclass_a_definition_names() {
    let p = stdlib_tree(
        "reader_metaclasses",
        "\
import sys
from typing import Protocol
class Meta(type): ...
class Made(metaclass=Meta):
    def size(self) -> int: ...
class Sized(Protocol):
    def size(self) -> int: ...
if sys.version_info >= (3, 99):
    class Later:
        def size(self) -> int: ...
else:
    class Later(metaclass=Meta):
        def size(self) -> int: ...
class Unknown(metaclass=Missing):
    def size(self) -> int: ...
class Derived(Made): ...
",
    );
    p.write(
        "stdlib/typing.pyi",
        &TYPING.replace(
            "Generic: _SpecialForm\n",
            "Generic: _SpecialForm\nProtocol: _SpecialForm\n",
        ),
    );
    let (rows, err) = dump_stdlib(&p);
    assert_eq!(err, "");
    let metaclasses: Vec<&str> = (rows.iter())
        .filter(|r| r.starts_with("M\t"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        metaclasses,
        [
            "M\tm.Later\tm.Meta",
            "M\tm.Made\tm.Meta",
            "M\tm.Sized\ttyping._ProtocolMeta"
        ]
    );
}
