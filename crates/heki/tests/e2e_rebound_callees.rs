//! A call through a name the project binds to another object (assumption R1), end to end
//! through the real binary: the call's targets are no longer every implementation it can run,
//! so `EFF101` does not claim the chain and reports it as heuristic, with "Every implementation"
//! open. The stores are those of the module defining the name (a `del` of the global, a
//! decorator applied by hand, a `del` in the class body, a store on the class object, also
//! through `setattr`, and `globals()`) and those of another module (by name, through `setattr`
//! with a string literal, `del` and `delattr`, on a class a subclass reaches through `super()`,
//! on a property, and `setattr` under a name heki cannot read on a module), for a call by name,
//! on an instance, on the class object, and through `super()`. Runtime mutations of `__code__`,
//! `__bases__`, and `__class__` are outside R1 and leave static bindings exact. The names nothing
//! binds again keep the exact report. A name the module body or the class body binds last to
//! one named object on every path is that object (`assigned = fast`, `body = fast`,
//! `Made = Other`, none of which waits), and one bound so on a branch is either object, a
//! target without the fact. `MUT114`'s claim that the changed object is what a cached function
//! returned rests on the same targets, and a module constant set through `setattr` is no
//! constant. A local bound once to a bound method or a `functools.partial` object calls what it
//! holds, exactly. A decorator binds the name to what it returns: `typing.final` and
//! `typing.override` return the function or class they are handed, and any other decorator may
//! return another object. A call through a name bound again gives what calling each object the
//! name may hold gives, an instance of either class or no known value, so a method called on its
//! result is no longer the definition's alone. A class object a value holds by its type (`cls`, a
//! parameter of `type[Base]`) reads no name: calling it constructs the class or a subclass.
//!
//! Every fixture marks each line with the report it must get ([`MARKS`]).

mod common;

use common::Project;
use serde_json::Value;

/// `(path, line, rule, open premises as (premise, cause))` of one report.
type Report = (String, u64, String, Vec<(String, String)>);

/// The mark ending a line, the rule reporting the line, and the premises its report leaves
/// open as `(premise, cause)` (none: exact).
type Mark = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const MARKS: &[Mark] = &[
    ("# EFF101", "EFF101", &[]),
    (
        "# EFF101 [heuristic]",
        "EFF101 [heuristic]",
        &[("Every implementation", "incomplete-targets")],
    ),
    (
        "# EFF101 [heuristic] and its import",
        "EFF101 [heuristic]",
        &[
            ("Every implementation", "incomplete-targets"),
            ("Every implementation", "incomplete-targets"),
        ],
    ),
    (
        "# EFF101 [heuristic] either",
        "EFF101 [heuristic]",
        &[("Every implementation", "implementation-without-the-fact")],
    ),
    (
        "# MUT114 heuristic",
        "MUT114",
        &[("Every implementation", "incomplete-targets")],
    ),
    ("# MUT114 exact", "MUT114", &[]),
    (
        "# EFF101 [heuristic] decorated",
        "EFF101 [heuristic]",
        &[("Every implementation", "decorated")],
    ),
    (
        "# MUT114 not cached",
        "MUT114",
        &[
            ("Cached", "cached-result-not-established"),
            ("Keyed", "cached-result-not-established"),
            ("Container kind", "cached-result-not-established"),
        ],
    ),
];

/// Every report of the rules [`MARKS`] names, before reports are grouped (`heki
/// dump-open-premises`).
fn reported(p: &Project) -> Vec<Report> {
    let select = "EFF101,MUT114";
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", select, "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: Value = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<_> = out["reports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let open = r["open_premises"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    (
                        o["premise"].as_str().unwrap().to_owned(),
                        o["cause"].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            (
                r["path"].as_str().unwrap().to_owned(),
                r["line"].as_u64().unwrap(),
                common::with_tier(
                    r["rule"].as_str().unwrap(),
                    r["certainty"].as_str().unwrap(),
                )
                .to_owned(),
                open,
            )
        })
        .collect();
    found.sort();
    found
}

/// The reports the marks of `files` ask for.
fn marked(files: &[(&str, &str)]) -> Vec<Report> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (i, line) in text.lines().enumerate() {
            let Some((_, rule, open)) = MARKS.iter().find(|(m, ..)| line.trim_end().ends_with(m))
            else {
                continue;
            };
            let open = open
                .iter()
                .map(|(p, c)| ((*p).to_owned(), (*c).to_owned()))
                .collect();
            out.push(((*path).to_owned(), i as u64 + 1, (*rule).to_owned(), open));
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)]) {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    assert_eq!(reported(&p), marked(files));
}

/// The module defining the names binds them again.
const OWN_MODULE: &str = r#"import functools
import os
import time


def fast(*args):
    return 1


def assigned():
    time.sleep(1)


def branch():
    time.sleep(1)


def deleted():
    time.sleep(1)


def recoded():
    time.sleep(1)


def cached():
    time.sleep(1)


def kept():
    time.sleep(1)


def late():
    time.sleep(1)


def patch_later():
    late.__code__ = fast.__code__


class Other:
    def run(self):
        return 1


class Base:
    def run(self):
        time.sleep(1)


class Rebased(Base):
    pass


class Plain:
    def run(self):
        time.sleep(1)


class Morph:
    def run(self):
        time.sleep(1)

    def morph(self):
        self.__class__ = Other

    def reset_class(self):
        del self.__class__


class C:
    def body(self):
        time.sleep(1)

    body = fast

    def removed(self):
        time.sleep(1)

    del removed

    def stored(self):
        time.sleep(1)

    def set_by_name(self):
        time.sleep(1)

    def recoded(self):
        time.sleep(1)

    def kept(self):
        time.sleep(1)


class Made:
    def __init__(self):
        time.sleep(1)


class Built:
    def __init__(self):
        time.sleep(1)


assigned = fast
if os.environ.get("FAST"):
    branch = fast
del deleted
deleted = fast
recoded.__code__ = fast.__code__
cached = functools.lru_cache(cached)
C.stored = fast
setattr(C, "set_by_name", fast)
C.recoded.__code__ = fast.__code__
Rebased.__bases__ = (Other,)
setattr(Rebased, "__bases__", (Other,))
delattr(Rebased, "__bases__")
Made = Other
Built.__init__ = fast
"#;

/// `globals()` may bind any name of the module.
const DYNAMIC: &str = r#"import time


def swapped():
    time.sleep(1)


globals()["swapped"] = print
"#;

const OWN_MODULE_CALLS: &str = r#"from pkg import dynamic, lib


async def assigned():
    lib.assigned()


async def branch():
    lib.branch()  # EFF101 [heuristic] either


async def deleted():
    lib.deleted()  # EFF101 [heuristic]


async def recoded():
    lib.recoded()  # EFF101


async def cached():
    lib.cached()  # EFF101 [heuristic]


async def kept():
    lib.kept()  # EFF101


async def late():
    lib.late()  # EFF101


async def body():
    lib.C().body()


async def removed():
    lib.C().removed()  # EFF101 [heuristic]


async def stored():
    lib.C().stored()  # EFF101 [heuristic]


async def set_by_name():
    lib.C().set_by_name()  # EFF101 [heuristic]


async def method_recoded():
    lib.C().recoded()  # EFF101


async def method_kept():
    lib.C().kept()  # EFF101


async def rebased():
    lib.Rebased().run()  # EFF101


async def plain():
    lib.Plain().run()  # EFF101


async def morph(m: lib.Morph):
    m.run()  # EFF101


async def made():
    lib.Made()


async def built():
    lib.Built()  # EFF101 [heuristic]


async def swapped():
    dynamic.swapped()  # EFF101 [heuristic] and its import
"#;

#[test]
fn a_name_its_own_module_binds_again_is_no_exact_target() {
    check_marks(
        "rebound_own_module",
        &[
            ("pkg/lib.py", OWN_MODULE),
            ("pkg/dynamic.py", DYNAMIC),
            ("pkg/app.py", OWN_MODULE_CALLS),
        ],
    );
}

/// The calls within the module defining the names see its stores too: a store on the class
/// object past its body, on every path, binds the method to the function stored (`C.stored =
/// fast`), which waits for nothing.
const IN_MODULE: &str = r#"import time


def fast(*args):
    return 1


def assigned():
    time.sleep(1)


def kept():
    time.sleep(1)


class C:
    def stored(self):
        time.sleep(1)

    def kept(self):
        time.sleep(1)


assigned = fast
C.stored = fast


async def calls_assigned():
    assigned()


async def calls_kept():
    kept()  # EFF101


async def calls_stored(c: C):
    c.stored()


async def calls_method_kept(c: C):
    c.kept()  # EFF101
"#;

#[test]
fn a_call_in_the_module_rebinding_the_name_is_no_exact_target() {
    check_marks("rebound_in_module", &[("pkg/lib.py", IN_MODULE)]);
}

const LIB: &str = r#"import time


def stored():
    time.sleep(1)


def set_by_name():
    time.sleep(1)


def deleted():
    time.sleep(1)


def deleted_by_call():
    time.sleep(1)


def recoded():
    time.sleep(1)


def kept():
    time.sleep(1)


class Other:
    def run(self):
        return 1


class Rebased:
    def run(self):
        time.sleep(1)


class Parent:
    def run(self):
        time.sleep(1)


class C:
    def stored(self):
        time.sleep(1)

    def set_by_name(self):
        time.sleep(1)

    def recoded(self):
        time.sleep(1)

    def kept(self):
        time.sleep(1)

    @property
    def prop(self):
        time.sleep(1)
        return 1

    @property
    def kept_prop(self):
        time.sleep(1)
        return 1
"#;

const UNNAMED: &str = r#"import time


def swapped():
    time.sleep(1)
"#;

/// Another module binds the names of `lib` and `unnamed` again.
const PATCHES: &str = r#"from pkg import lib, unnamed


def fast(*args):
    return 1


lib.stored = fast
setattr(lib, "set_by_name", fast)
del lib.deleted
delattr(lib, "deleted_by_call")
lib.recoded.__code__ = fast.__code__
lib.C.stored = fast
setattr(lib.C, "set_by_name", fast)
lib.C.recoded.__code__ = fast.__code__
lib.C.prop = property(fast)
lib.Rebased.__bases__ = (lib.Other,)
lib.Parent.run = fast
for name in ["swapped"]:
    setattr(unnamed, name, fast)
"#;

const OTHER_MODULE_CALLS: &str = r#"from pkg import lib, unnamed


class Child(lib.Parent):
    def run(self):
        super().run()


async def stored():
    lib.stored()  # EFF101 [heuristic]


async def set_by_name():
    lib.set_by_name()  # EFF101 [heuristic]


async def deleted():
    lib.deleted()  # EFF101 [heuristic]


async def deleted_by_call():
    lib.deleted_by_call()  # EFF101 [heuristic]


async def recoded():
    lib.recoded()  # EFF101


async def kept():
    lib.kept()  # EFF101


async def method_stored():
    lib.C().stored()  # EFF101 [heuristic]


async def method_set_by_name():
    lib.C().set_by_name()  # EFF101 [heuristic]


async def method_recoded():
    lib.C().recoded()  # EFF101


async def method_kept():
    lib.C().kept()  # EFF101


async def on_the_class(c: lib.C):
    lib.C.stored(c)  # EFF101 [heuristic]


async def kept_on_the_class(c: lib.C):
    lib.C.kept(c)  # EFF101


async def prop():
    return lib.C().prop  # EFF101 [heuristic]


async def kept_prop():
    return lib.C().kept_prop  # EFF101


async def rebased():
    lib.Rebased().run()  # EFF101


async def through_super():
    Child().run()  # EFF101 [heuristic]


async def swapped():
    unnamed.swapped()  # EFF101 [heuristic]
"#;

#[test]
fn a_name_another_module_binds_again_is_no_exact_target() {
    check_marks(
        "rebound_elsewhere",
        &[
            ("pkg/lib.py", LIB),
            ("pkg/unnamed.py", UNNAMED),
            ("pkg/patches.py", PATCHES),
            ("pkg/app.py", OTHER_MODULE_CALLS),
        ],
    );
}

/// Without the stores, every call keeps its exact report.
#[test]
fn the_same_names_bound_once_are_exact_targets() {
    let calls = OTHER_MODULE_CALLS.replace("# EFF101 [heuristic]", "# EFF101");
    check_marks(
        "rebound_nowhere",
        &[
            ("pkg/lib.py", LIB),
            ("pkg/unnamed.py", UNNAMED),
            ("pkg/patches.py", "from pkg import lib, unnamed\n"),
            ("pkg/app.py", &calls),
        ],
    );
}

const IMPORTED_MODELS: &str = r#"import time


class Backend:
    def get(self, url):
        time.sleep(1)

    @property
    def data(self):
        time.sleep(1)
        return 1


def fetch(url):
    time.sleep(1)


class Helper:
    pass


class Other:
    def get(self, url):
        time.sleep(1)
"#;

const IMPORTED_REMOTE: &str = r#"class Backend:
    def get(self, url):
        return None


class Helper:
    def get(self, url):
        return None
"#;

/// A module holding the same module under several import names, aliases read through two of
/// them (one a class only a type checker reads elsewhere), and calls through each. A value an
/// `isinstance` call or a class pattern tests against such a class keeps its report.
const IMPORT_NAMES: &str = r#"from typing import TYPE_CHECKING

import pkg.models as backend
import pkg.models as by_setattr
import pkg.models as deleted
import pkg.models as kept
import pkg.models as stored_back
import pkg.models as beside
import pkg.models as tested

Chosen = backend.Backend
KeptHere = kept.Backend
client = backend.Backend()

if TYPE_CHECKING:

    class Typed:
        def get(self, url): ...

else:
    Typed = backend.Backend


async def stored(url):
    backend.Backend().get(url)  # EFF101 [heuristic]


async def set_by_name(url):
    by_setattr.Backend().get(url)  # EFF101 [heuristic]


async def deleted_by_del(url):
    deleted.Backend().get(url)  # EFF101 [heuristic]


async def through_an_alias(url):
    Chosen().get(url)  # EFF101 [heuristic]


async def through_a_typed_alias(url):
    Typed().get(url)  # EFF101 [heuristic]


async def tested_by_isinstance(client, url):
    if isinstance(client, backend.Backend):
        client.get(url)  # EFF101 [heuristic]
    else:
        client.get(url)


async def tested_by_a_class_pattern(client, url):
    match client:
        case Chosen():
            client.get(url)  # EFF101 [heuristic]


async def tested_on_a_known_instance(url):
    client = kept.Backend()
    if isinstance(client, backend.Backend):
        client.get(url)  # EFF101


async def tested_on_any_object(client: object, url):
    if isinstance(client, backend.Backend):
        client.get(url)  # EFF101 [heuristic]


async def tested_again_on_the_class(client, url):
    if isinstance(client, backend.Backend):
        if isinstance(client, kept.Backend):
            client.get(url)  # EFF101


async def through_a_global(url):
    client.get(url)  # EFF101 [heuristic]


async def kept_module(url):
    kept.Backend().get(url)  # EFF101


async def kept_module_alias(url):
    KeptHere().get(url)  # EFF101


async def stored_back_module(url):
    stored_back.Backend().get(url)  # EFF101


async def beside_module(url):
    beside.Backend().get(url)  # EFF101


async def stored_by_a_test(url):
    tested.Backend().get(url)  # EFF101
"#;

/// Another module reading the import names of [`IMPORT_NAMES`]: a class body binding a name to
/// a class or a function read through one, and a class statement reading its base so. A value
/// of a class such a statement may derive from is an instance of a subclass the statement makes
/// only where its base is that class, which the lookup reads. A subclass whose other base was
/// read so finds the method in its first base, but the other base may bind `__new__`, so a
/// value of the subclass may be what that `__new__` returned.
const IMPORT_NAMES_READ: &str = r#"from pkg import app
from pkg.app import backend, kept
from pkg.models import Backend, Other

KeptChosen = kept.Backend


class Holder:
    Client = backend.Backend
    fetch = staticmethod(backend.fetch)
    KeptClient = kept.Backend

    async def on_instance(self, url):
        self.Client().get(url)  # EFF101 [heuristic]

    async def kept_on_instance(self, url):
        self.KeptClient().get(url)  # EFF101


class Derived(backend.Backend):
    pass


class KeptDerived(kept.Backend):
    pass


async def through_a_class_attribute(url):
    Holder.Client().get(url)  # EFF101 [heuristic]


async def through_a_class_attribute_read(url):
    made = Holder.Client
    made().get(url)  # EFF101 [heuristic]


async def through_an_instance_alias(url):
    Holder().Client().get(url)  # EFF101 [heuristic]
    made = Holder().Client
    made().get(url)  # EFF101 [heuristic]


async def through_a_kept_instance_alias(url):
    Holder().KeptClient().get(url)  # EFF101
    made = Holder().KeptClient
    made().get(url)  # EFF101


async def through_a_class_attribute_function(url):
    Holder.fetch(url)  # EFF101 [heuristic]


async def through_a_base(url):
    Derived().get(url)  # EFF101 [heuristic]


async def through_a_kept_base(url):
    KeptDerived().get(url)  # EFF101


class Helped(backend.Helper, kept.Other):
    pass


class Shadowed:
    backend = kept
    Client = backend.Backend


class Adapter(backend.Backend):
    async def load(self, url):
        super().get(url)  # EFF101 [heuristic]

    async def read(self):
        return super().data  # EFF101 [heuristic]


class Mixed(kept.Backend, backend.Helper):
    async def load(self, url):
        super().get(url)  # EFF101


async def through_a_first_base(url):
    Mixed().get(url)  # EFF101 [heuristic]


class KeptAdapter(kept.Backend):
    async def load(self, url):
        super().get(url)  # EFF101

    async def read(self):
        return super().data  # EFF101


async def a_property_through_a_base():
    return Derived().data  # EFF101 [heuristic]


async def through_a_class_body_name(url):
    Shadowed.Client().get(url)  # EFF101


async def on_a_base_instance(client: Backend, url):
    client.get(url)  # EFF101


async def on_an_instance_with_another_base(client: Other, url):
    client.get(url)  # EFF101 [heuristic]


async def through_the_module(url):
    app.backend.Backend().get(url)  # EFF101 [heuristic]


async def through_the_name(url):
    backend.Backend().get(url)  # EFF101 [heuristic]


async def kept_name(url):
    kept.Backend().get(url)  # EFF101


async def kept_alias(url):
    KeptChosen().get(url)  # EFF101
"#;

/// Another module stores into import names of `pkg.app`: another module, by name, through
/// `setattr` and by `del`; the module the import bound, back; another name.
const IMPORT_NAMES_PATCHES: &str = r#"import pkg.models
import pkg.remote


def switch():
    from pkg import app

    app.backend = pkg.remote
    setattr(app, "by_setattr", pkg.remote)
    del app.deleted
    app.stored_back = pkg.models
    app.other = pkg.remote
"#;

/// A test module storing into an import name, which production code never runs.
const IMPORT_NAMES_TEST: &str = r#"import pkg.remote
from pkg import app


def test_switch():
    app.tested = pkg.remote
"#;

/// A name an import binds holds the module it imported, until another module stores another
/// object into it: a call through the name, an alias or a global bound through it, and another
/// module's read of it are then no exact target. A store of the imported module back, a store
/// into another name, and a test module's store keep it.
#[test]
fn an_import_name_another_module_stores_into_is_no_exact_target() {
    check_marks(
        "import_names_stored",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/app.py", IMPORT_NAMES),
            ("pkg/reader.py", IMPORT_NAMES_READ),
            ("pkg/patches.py", IMPORT_NAMES_PATCHES),
            ("tests/test_app.py", IMPORT_NAMES_TEST),
        ],
    );
}

/// Without the stores, every call through an import name keeps its exact report.
#[test]
fn import_names_nothing_stores_into_are_exact_targets() {
    let exact = |text: &str| text.replace("# EFF101 [heuristic]", "# EFF101");
    check_marks(
        "import_names_kept",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/app.py", &exact(IMPORT_NAMES)),
            ("pkg/reader.py", &exact(IMPORT_NAMES_READ)),
            ("pkg/patches.py", "from pkg import app\n"),
        ],
    );
}

/// The import names of a module that binds some of them again itself (one only for a type
/// checker).
const REBOUND_HERE_IMPORTS: &str = r#"import importlib
import os
from typing import TYPE_CHECKING

import pkg.models as assigned
import pkg.models as switched
import pkg.models as imported
import pkg.models as from_imported
import pkg.models as deleted
import pkg.models as read_only
import pkg.models as typed
from pkg import remote

if TYPE_CHECKING:
    import pkg.remote as typed
"#;

/// [`REBOUND_HERE_IMPORTS`] bound again: on a path of the module body to what a call gives, in
/// a function after `global` by an assignment, an import, a from-import, and `del` (the
/// module's `__getattr__` then gives the name), and only read after `global`.
const REBOUND_HERE_BINDINGS: &str = r#"
if os.environ.get("BACKEND"):
    assigned = importlib.import_module(os.environ["BACKEND"])


def switch():
    global switched, imported, from_imported, deleted
    switched = remote
    import pkg.remote as imported
    from pkg import remote as from_imported

    del deleted


def __getattr__(name):
    return remote


def show():
    global read_only
    return read_only
"#;

/// Calls through each name of [`REBOUND_HERE_IMPORTS`].
const REBOUND_HERE_CALLS: &str = r#"

async def through_assigned(url):
    assigned.Backend().get(url)  # EFF101 [heuristic]


async def through_switched(url):
    switched.Backend().get(url)  # EFF101 [heuristic]


async def through_imported(url):
    imported.Backend().get(url)  # EFF101 [heuristic]


async def through_from_imported(url):
    from_imported.Backend().get(url)  # EFF101 [heuristic]


async def through_deleted(url):
    deleted.Backend().get(url)  # EFF101 [heuristic]


async def through_read_only(url):
    read_only.Backend().get(url)  # EFF101


async def through_a_local_import(url):
    import pkg.models as switched

    switched.Backend().get(url)  # EFF101


async def through_a_name_typed_apart(url):
    typed.Backend().get(url)  # EFF101
"#;

/// A module whose star import binds one of its import names to another module, one to the
/// module the import bound, and none to the third.
const STARRED: &str = r#"import pkg.models as backend
import pkg.models as same
import pkg.models as unlisted
import pkg.models as configured
from pkg.star_source import *


async def through_backend(url):
    backend.Backend().get(url)  # EFF101 [heuristic]


async def through_same(url):
    same.Backend().get(url)  # EFF101


async def through_unlisted(url):
    unlisted.Backend().get(url)  # EFF101


async def through_configured(url):
    configured.Backend().get(url)  # EFF101 [heuristic]
"#;

/// The module [`STARRED`] star-imports. It binds `configured` again while it loads.
const STAR_SOURCE: &str = r#"import pkg.remote as backend
import pkg.models as same
import pkg.models as configured


def configure():
    global configured
    configured = backend


configure()
"#;

/// A module binding its import name through `globals()`.
const GLOBALS_HERE: &str = r#"import pkg.models as backend
from pkg import remote

globals()["backend"] = remote


async def fetch(url):
    backend.Backend().get(url)  # EFF101 [heuristic]
"#;

/// A module star-importing a module outside the project after its import, which may bind any
/// name, as it may a definition's.
const STARRED_OUTSIDE: &str = r#"import pkg.models as backend
from json import *


async def fetch(url):
    backend.Backend().get(url)  # EFF101 [heuristic]
"#;

/// Another module reading names of [`REBOUND_HERE_IMPORTS`] and [`STARRED`].
const REBOUND_HERE_READ: &str = r#"from pkg.rebound_here import read_only, switched
from pkg.starred import backend, same


async def through_switched(url):
    switched.Backend().get(url)  # EFF101 [heuristic]


async def through_read_only(url):
    read_only.Backend().get(url)  # EFF101


async def through_backend(url):
    backend.Backend().get(url)  # EFF101 [heuristic]


async def through_same(url):
    same.Backend().get(url)  # EFF101
"#;

/// A name a module's import binds holds the module it imported until the module binds the name
/// again itself: on a path of its body, in a function after `global` (an assignment, an import,
/// `del`), through `globals()`, or by a star import after the import that binds it to another
/// object. A call through the name, in the module and in another module importing the name, is
/// then no exact target. A name a function only reads after `global`, and one a star import
/// binds to the same module or not at all, keep it.
#[test]
fn an_import_name_its_own_module_binds_again_is_no_exact_target() {
    let rebound_here = format!("{REBOUND_HERE_IMPORTS}{REBOUND_HERE_BINDINGS}{REBOUND_HERE_CALLS}");
    check_marks(
        "import_names_rebound_here",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/rebound_here.py", &rebound_here),
            ("pkg/starred.py", STARRED),
            ("pkg/star_source.py", STAR_SOURCE),
            ("pkg/globals_here.py", GLOBALS_HERE),
            ("pkg/starred_outside.py", STARRED_OUTSIDE),
            ("pkg/reader.py", REBOUND_HERE_READ),
        ],
    );
}

/// Without the bindings, every call through those import names keeps its exact report.
#[test]
fn import_names_their_module_binds_once_are_exact_targets() {
    let exact = |text: &str| text.replace("# EFF101 [heuristic]", "# EFF101");
    let kept = format!("{REBOUND_HERE_IMPORTS}{}", exact(REBOUND_HERE_CALLS));
    let unstarred = |text: &str| exact(text).replace("from json import *\n", "");
    check_marks(
        "import_names_bound_once",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/rebound_here.py", &kept),
            ("pkg/starred.py", &exact(STARRED)),
            ("pkg/star_source.py", "import pkg.models as same\n"),
            (
                "pkg/globals_here.py",
                &exact(GLOBALS_HERE).replace("globals()[\"backend\"] = remote\n", ""),
            ),
            ("pkg/starred_outside.py", &unstarred(STARRED_OUTSIDE)),
            ("pkg/reader.py", &exact(REBOUND_HERE_READ)),
        ],
    );
}

/// A module whose import names helpers of another module store into through a parameter, one
/// of them its own helper, and a function they store another object into the same way.
const HANDED_IMPORTS: &str = r#"import time

import pkg.models as models
import pkg.models as by_call
import pkg.models as by_keyword
import pkg.models as by_default
import pkg.models as handed_on
import pkg.models as by_setattr
import pkg.models as by_own_helper
import pkg.models as typed
import pkg.models as kept
import pkg.models as by_a_test
from pkg.models import Backend


def slow(url):
    time.sleep(1)


fetch = slow


class Client:
    def send(self, url):
        time.sleep(1)


client = Client()


def install_here(module, value):
    module.by_own_helper = value


async def through_by_call(url):
    by_call.Backend().get(url)  # EFF101 [heuristic]


async def through_by_keyword(url):
    by_keyword.Backend().get(url)  # EFF101 [heuristic]


async def through_by_default(url):
    by_default.Backend().get(url)  # EFF101 [heuristic]


async def through_handed_on(url):
    handed_on.Backend().get(url)  # EFF101 [heuristic]


async def through_by_setattr(url):
    by_setattr.Backend().get(url)  # EFF101 [heuristic]


async def through_by_own_helper(url):
    by_own_helper.Backend().get(url)  # EFF101 [heuristic]


async def through_typed(url):
    typed.Backend().get(url)  # EFF101 [heuristic]


async def through_kept(url):
    kept.Backend().get(url)  # EFF101


async def through_by_a_test(url):
    by_a_test.Backend().get(url)  # EFF101


async def through_fetch(url):
    fetch(url)  # EFF101


async def through_a_reexported_class(url):
    Backend().get(url)  # EFF101 [heuristic]


async def through_its_own_module(url):
    models.Backend().get(url)  # EFF101


async def through_a_client_of_the_same_class(url):
    client.send(url)  # EFF101
"#;

/// The helpers storing through their parameter, by name and through `setattr`, one through a
/// default naming [`HANDED_IMPORTS`], one reached through another function handing its own
/// parameter on, one typed as any module, and the calls handing them the module by position, by
/// keyword, and not at all. One replaces a class the module imports from another module, one
/// stores the function the module's own alias holds into it, and one stores a client of the class
/// the module's own client is of.
/// One stores into another name, and one is handed another module.
const HANDED_HELPERS: &str = r#"from types import ModuleType

from pkg import handed, remote


def install(module):
    module.by_call = remote


def install_by_keyword(*, module):
    module.by_keyword = remote


def install_by_default(module=handed):
    module.by_default = remote


def install_on(module):
    module.handed_on = remote


def hand_on(module):
    install_on(module)


def set_by_name(module):
    setattr(module, "by_setattr", remote)


def install_typed(module: ModuleType):
    module.typed = remote


def restore_fetch(module):
    module.fetch = handed.slow


def store_other(module):
    module.other = remote


def replace_backend(module):
    module.Backend = remote.Backend


def configure(module):
    module.client = handed.Client()


def keep(module):
    module.kept = remote


def install_for_tests(module):
    module.by_a_test = remote


install(handed)
install_by_keyword(module=handed)
install_by_default()
hand_on(handed)
set_by_name(handed)
install_typed(handed)
restore_fetch(handed)
store_other(handed)
replace_backend(handed)
configure(handed)
keep(remote)
handed.install_here(handed, remote)
"#;

/// A test module handing a helper the module, which production code never runs.
const HANDED_IN_A_TEST: &str = r#"from pkg import handed, helpers


def test_install():
    helpers.install_for_tests(handed)
"#;

/// A module's import name holds what a helper of another module stores through its parameter
/// (untyped or typed as any module) once a call hands the helper the module by name, by keyword,
/// as the parameter's default, or through a parameter of another function handed on to it, also
/// a helper of the module itself: a call through the name is then no exact target. A store into
/// another name, a store into another module, and a test module's handover keep it, as do the
/// module a replaced import name was imported from, and a store into a global the module binds
/// by assignment: one restoring the function it held, or one of a value of the class it held.
#[test]
fn a_name_a_helper_stores_into_through_its_parameter_is_no_exact_target() {
    check_marks(
        "import_names_handed",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/handed.py", HANDED_IMPORTS),
            ("pkg/helpers.py", HANDED_HELPERS),
            ("tests/test_handed.py", HANDED_IN_A_TEST),
        ],
    );
}

/// Without the calls handing the helpers the module, every call keeps its exact report.
#[test]
fn names_no_helper_is_handed_are_exact_targets() {
    let exact = |text: &str| text.replace("# EFF101 [heuristic]", "# EFF101");
    let helpers = HANDED_HELPERS
        .split("\n\n\ninstall(handed)")
        .next()
        .unwrap();
    let helpers = helpers.replace("module=handed", "module=remote");
    check_marks(
        "import_names_not_handed",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/handed.py", &exact(HANDED_IMPORTS)),
            ("pkg/helpers.py", &format!("{helpers}\n")),
        ],
    );
}

/// A module importing a model base class, another module deriving a model from it through its
/// import name, and a helper storing another module into that name through its parameter.
const HANDED_BASE_COMPAT: &str = "from django.db import models\n";

const HANDED_BASE_SERVICE: &str = r#"from django.db import models as dj

from pkg.compat import models


class Item(models.Model):
    pass


class Entry(models.Model):
    @classmethod
    async def load(cls, pk):
        return cls.objects.get(pk=pk)  # EFF101


class Special(Entry):
    objects = dj.Manager()


class Order(models.Model):
    objects = models.Manager()


async def load(pk):
    return Item.objects.get(pk=pk)  # EFF101


async def load_order(pk):
    return Order.objects.get(pk=pk)  # EFF101
"#;

const HANDED_BASE_STORE: &str = r#"from django.contrib.gis.db import models

from pkg import compat


def enable_gis(module):
    module.models = models


enable_gis(compat)
"#;

const HANDED_BASE_STORED: &str = r#"from django.contrib.gis.db import models

from pkg import compat

compat.models = models
"#;

/// A store through a parameter is read by a call through the name alone: a class statement
/// reading its base through the name keeps the lookups its bases give, as before.
#[test]
fn a_base_read_through_a_name_a_helper_stores_into_keeps_its_lookups() {
    check_marks(
        "base_through_a_handed_name",
        &[
            ("pkg/compat.py", HANDED_BASE_COMPAT),
            ("pkg/service.py", HANDED_BASE_SERVICE),
            ("pkg/store.py", HANDED_BASE_STORE),
        ],
    );
}

/// A module storing another module into the import name directly (`compat.models = models`):
/// the base, and a manager a class body reads through the name, may be another class, so the
/// manager is one candidate.
#[test]
fn a_base_read_through_a_name_another_module_stores_into_gives_one_candidate_manager() {
    let service = HANDED_BASE_SERVICE.replace("# EFF101", "# EFF101 [heuristic]");
    check_marks(
        "base_through_a_stored_name",
        &[
            ("pkg/compat.py", HANDED_BASE_COMPAT),
            ("pkg/service.py", &service),
            ("pkg/store.py", HANDED_BASE_STORED),
        ],
    );
}

const SWAPPED_BACKEND: &str = r#"from django.contrib.gis.db import models

import pkg.backend

pkg.backend = models
"#;

/// A model deriving from a class read through a submodule its package binds to another module
/// (`pkg.backend = models`), and a subclass binding the same manager itself: the manager of
/// `cls` is one candidate.
#[test]
fn a_manager_past_a_swapped_submodule_base_gives_one_candidate() {
    let service = r#"from django.db import models

from pkg.api import backend


class Item(backend.Model):
    @classmethod
    async def load(cls, pk):
        return cls.objects.get(pk=pk)  # EFF101 [heuristic]


class Child(Item):
    objects = models.Manager()
"#;
    check_marks(
        "manager_past_a_swapped_submodule",
        &[
            (
                "pkg/backend.py",
                "from django.db.models import Manager, Model\n",
            ),
            ("pkg/api.py", "from pkg import backend\n"),
            ("pkg/setup.py", SWAPPED_BACKEND),
            ("pkg/service.py", service),
        ],
    );
}

/// A module replacing a submodule on its package (`pkg.models = remote`).
const SUBMODULE_SWAP: &str = r#"import pkg.models
from pkg import remote

pkg.models = remote


async def through_the_package_here(url):
    pkg.models.Backend().get(url)  # EFF101 [heuristic]
"#;

/// Reads of the submodule [`SUBMODULE_SWAP`] replaces: through the package's attribute, an
/// import of it by another name, and a from-import of it from the package. A from-import of its
/// class reads the submodule itself.
const SUBMODULE_READ: &str = r#"from pkg import swap
import pkg.models
import pkg.models as aliased
from pkg import models
from pkg.models import Backend


async def through_the_package(url):
    pkg.models.Backend().get(url)  # EFF101 [heuristic]


async def through_an_alias(url):
    aliased.Backend().get(url)  # EFF101 [heuristic]


async def through_a_from_import(url):
    models.Backend().get(url)  # EFF101 [heuristic]


async def through_the_submodule(url):
    Backend().get(url)  # EFF101
"#;

/// A package's attribute naming its submodule holds what code stores into it: a read of the
/// submodule through the package, in the storing module and in another one, is then no exact
/// target. A from-import of a name of the submodule reads the submodule itself and keeps it.
#[test]
fn a_submodule_its_package_holds_another_object_for_is_no_exact_target() {
    check_marks(
        "submodule_swapped",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/swap.py", SUBMODULE_SWAP),
            ("pkg/reader.py", SUBMODULE_READ),
        ],
    );
}

/// A helper storing into the attribute through its parameter, handed the package
/// (`def swap_models(package): package.models = remote`, then `swap_models(pkg)`), binds it
/// the same way.
#[test]
fn a_submodule_a_helper_swaps_through_its_parameter_is_no_exact_target() {
    let swap = r#"import pkg
from pkg import remote


def swap_models(package):
    package.models = remote


swap_models(pkg)
"#;
    check_marks(
        "submodule_swapped_through_a_parameter",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/swap.py", swap),
            ("pkg/reader.py", SUBMODULE_READ),
        ],
    );
}

/// Without the store, every read of the submodule keeps its exact report.
#[test]
fn a_submodule_its_package_holds_alone_is_an_exact_target() {
    let exact = |text: &str| text.replace("# EFF101 [heuristic]", "# EFF101");
    check_marks(
        "submodule_kept",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            (
                "pkg/swap.py",
                &exact(SUBMODULE_SWAP).replace("pkg.models = remote\n", ""),
            ),
            ("pkg/reader.py", &exact(SUBMODULE_READ)),
        ],
    );
}

/// A module binding its import names again before its class statements read a base through them:
/// on a path of its body, and in a function the body calls. The other names keep their class
/// there: bound again after the statement, deleted, bound in a function nothing calls while the
/// module loads, bound to `None` where the import fails, and to a class type checkers alone see.
const BASES_HERE_BINDINGS: &str = r#"import importlib
import os
import time
from typing import TYPE_CHECKING

import pkg.models as called
import pkg.models as deleted
import pkg.models as kept
import pkg.models as later
import pkg.models as loaded
import pkg.models as restored
import pkg.models as switched
from pkg import remote
from pkg.models import Backend as Chosen

if TYPE_CHECKING:

    class Stub:
        def get(self, url) -> None: ...

else:
    from pkg.models import Backend as Stub

try:
    import pkg.models as optional
except ImportError:
    optional = None

if os.environ.get("BACKEND"):
    switched = importlib.import_module(os.environ["BACKEND"])
    restored = importlib.import_module(os.environ["BACKEND"])
    Chosen = switched.Backend


def load():
    global loaded
    loaded = importlib.import_module("pkg.remote")


load()


def call():
    global called
    called = remote
"#;

/// The classes of [`BASES_HERE_BINDINGS`] and what is looked up past them. A name the class or a
/// base before the one read so binds is no lookup of that base.
const BASES_HERE: &str = r#"

class Adapter(switched.Backend):
    async def load(self, url):
        super().get(url)  # EFF101 [heuristic]

    async def read(self):
        return super().data  # EFF101 [heuristic]

    async def own(self, url):
        self.get(url)  # EFF101 [heuristic]

    def send(self):
        time.sleep(1)


class Below(Adapter):
    pass


class First(kept.Backend, switched.Helper):
    async def load(self, url):
        super().get(url)  # EFF101


class ByClass(Chosen):
    pass


class Loaded(loaded.Backend):
    pass


class Called(called.Backend):
    pass


class Later(later.Backend):
    pass


class Deleted(deleted.Backend):
    pass


class Optional(optional.Backend):
    pass


class OnStub(Stub):
    pass


class Restored(restored.Backend):
    pass


import pkg.models as restored


class AfterRestored(restored.Backend):
    pass


async def inherited(url):
    Adapter().get(url)  # EFF101 [heuristic]


async def inherited_twice(url):
    Below().get(url)  # EFF101 [heuristic]


async def a_property():
    return Adapter().data  # EFF101 [heuristic]


async def through_a_from_import(url):
    ByClass().get(url)  # EFF101 [heuristic]


async def through_a_loader(url):
    Loaded().get(url)  # EFF101 [heuristic]


async def defined_in_the_class():
    Adapter().send()  # EFF101


async def defined_in_the_class_below():
    Below().send()  # EFF101


async def found_in_the_first_base(url):
    First().get(url)  # EFF101


async def bound_in_a_function_nothing_calls(url):
    Called().get(url)  # EFF101


async def bound_after_the_class(url):
    Later().get(url)  # EFF101


async def deleted_after_the_class(url):
    Deleted().get(url)  # EFF101


async def none_where_the_import_fails(url):
    Optional().get(url)  # EFF101


async def a_stub_for_type_checkers(url):
    OnStub().get(url)  # EFF101


async def restored_after_the_class(url):
    Restored().get(url)  # EFF101 [heuristic]


async def restored_before_the_class(url):
    AfterRestored().get(url)  # EFF101


def build():
    class Local(switched.Backend):
        pass

    return Local()


async def a_class_made_in_a_function(url):
    build().get(url)  # EFF101 [heuristic]


def build_kept():
    class Local(kept.Backend):
        pass

    return Local()


async def the_class_by_a_kept_name(url):
    build_kept().get(url)  # EFF101


if os.environ.get("LATER"):
    later = importlib.import_module(os.environ["LATER"])

del deleted
"#;

/// A base a class statement reads through an import name its module may have bound to another
/// object by then is one candidate: what a lookup finds past the class is no exact target, and
/// what the class or an earlier base binds stays one.
#[test]
fn a_base_read_through_an_import_name_bound_again_before_it_is_one_candidate() {
    check_marks(
        "bases_bound_again_here",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/here.py", &format!("{BASES_HERE_BINDINGS}{BASES_HERE}")),
        ],
    );
}

/// A function storing another module into the import name `backend`.
const STORING: &str = r#"def load():
    global backend
    backend = importlib.import_module("pkg.remote")


"#;

/// What the module body does with a function storing into the import name before its class
/// statement reads a base through it, and whether the store may have run by then. A read that
/// runs nothing (`decorated_class`) counts as one that does.
const STORE_RUNS: &[(&str, &str, bool)] = &[
    (
        "through_setup",
        "LOAD def setup():\n    load()\n\n\nsetup()\n",
        true,
    ),
    (
        "conditional_def",
        "if os.environ.get(\"BACKEND\"):\n\n    def load():\n        global backend\n        \
         backend = importlib.import_module(\"pkg.remote\")\n\nelse:\n\n    def load():\n        \
         return None\n\n\nload()\n",
        true,
    ),
    (
        "init",
        "class Setup:\n    def __init__(self):\n        global backend\n        \
         backend = importlib.import_module(\"pkg.remote\")\n\n\nSetup()\n",
        true,
    ),
    ("table", "LOAD for step in [load]:\n    step()\n", true),
    (
        "either_value",
        "LOAD step = load if os.environ.get(\"BACKEND\") else print\nstep()\n",
        true,
    ),
    ("in_a_lambda", "LOAD (lambda: load())()\n", true),
    ("class_body", "LOAD class Setup:\n    load()\n", true),
    (
        "decorated_class",
        "LOAD @functools.total_ordering\nclass Setup:\n    def __lt__(self, other):\n        \
         load()\n        return False\n",
        true,
    ),
    (
        "by_a_decorator",
        "LOAD def register(function):\n    load()\n    return function\n\n\n\
         @register\ndef handler():\n    return 1\n",
        true,
    ),
    ("setup_not_run", "LOAD def setup():\n    load()\n", false),
    (
        "class_not_used",
        "class Setup:\n    def load(self):\n        global backend\n        \
         backend = importlib.import_module(\"pkg.remote\")\n",
        false,
    ),
    ("called_after", "LOAD", false),
];

/// A class statement reads one candidate where a function storing another object into the import
/// name may have run before it, however the module body runs it; the class itself where nothing
/// that may run by then reads the function.
#[test]
fn a_base_is_one_candidate_where_a_store_into_its_import_name_may_have_run() {
    let mut files = vec![
        ("pkg/models.py".to_owned(), IMPORTED_MODELS.to_owned()),
        ("pkg/remote.py".to_owned(), IMPORTED_REMOTE.to_owned()),
    ];
    for (name, body, runs) in STORE_RUNS {
        let mark = if *runs { " [heuristic]" } else { "" };
        let after = if *name == "called_after" {
            "\n\nload()\n"
        } else {
            ""
        };
        let body = body.replace("LOAD ", STORING).replace("LOAD", STORING);
        files.push((
            format!("pkg/{name}.py"),
            format!(
                "import functools\nimport importlib\nimport os\n\nimport pkg.models as backend\n\n\n\
                 {body}\n\nclass Client(backend.Backend):\n    pass\n\n\nasync def send(url):\n    \
                 Client().get(url)  # EFF101{mark}\n{after}"
            ),
        ));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (&**p, &**t)).collect();
    check_marks("stores_run_before_a_class", &files);
}

/// The import below a class statement is not what its base read: the binding above it is.
const IMPORTED_BELOW: &str = r#"import importlib
import os

backend = importlib.import_module(os.environ["BACKEND"])


class Above(backend.Backend):
    pass


import pkg.models as backend


class Below(backend.Backend):
    pass


async def a_class_above_the_import(url):
    Above().get(url)  # EFF101 [heuristic]


async def a_class_below_the_import(url):
    Below().get(url)  # EFF101
"#;

#[test]
fn a_base_read_above_the_import_of_its_name_is_one_candidate() {
    check_marks(
        "bases_bound_above_the_import",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/here.py", IMPORTED_BELOW),
        ],
    );
}

/// Without the bindings before the class statements, every lookup keeps its exact report.
#[test]
fn a_base_read_through_an_import_name_bound_once_is_the_class() {
    let once = BASES_HERE_BINDINGS
        .replace("    switched = importlib", "    other = importlib")
        .replace("    restored = importlib", "    other = importlib")
        .replace("    Chosen = switched.Backend\n", "")
        .replace("\nload()\n", "\n");
    let exact = BASES_HERE.replace("# EFF101 [heuristic]", "# EFF101");
    check_marks(
        "bases_bound_once_here",
        &[
            ("pkg/models.py", IMPORTED_MODELS),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/here.py", &format!("{once}{exact}")),
        ],
    );
}

/// Annotations naming a class through an import name the module binds again, at each place an
/// annotation types a value, and through one it binds once.
const ANNOTATED_HERE: &str = r#"import importlib
import os

import pkg.models as fetched
import pkg.models as kept
import pkg.models as switched

try:
    import pkg.models as optional
except ImportError:
    optional = None

if os.environ.get("BACKEND"):
    switched = importlib.import_module(os.environ["BACKEND"])


def retry():
    global optional
    if optional is None:
        import pkg.models as optional


def fetch_another():
    global fetched
    import pkg.remote as fetched


async def a_parameter(client: switched.Backend, url):
    client.get(url)  # EFF101 [heuristic]


def make(url) -> switched.Backend:
    return registry[url]


async def a_result(url):
    make(url).get(url)  # EFF101 [heuristic]


async def a_local(value, url):
    client: switched.Backend = value
    client.get(url)  # EFF101 [heuristic]


class Holder:
    client: switched.Backend

    def __init__(self, client):
        self.client = client

    async def an_attribute(self, url):
        self.client.get(url)  # EFF101 [heuristic]


async def a_generic(client: switched.Typed[int], url):
    client.get(url)  # EFF101 [heuristic]


async def an_element(clients: list[switched.Backend], url):
    clients[0].get(url)  # EFF101 [heuristic]


async def a_class_object(cls: type[switched.Backend], url):
    cls().get(url)  # EFF101 [heuristic]


async def bound_in_a_function(client: fetched.Backend, url):
    client.get(url)  # EFF101 [heuristic]


async def imported_again_in_a_function(client: "optional.Backend", url):
    client.get(url)  # EFF101


async def a_kept_generic(client: kept.Typed[int], url):
    client.get(url)  # EFF101


async def a_kept_class_object(cls: type[kept.Backend], url):
    cls().get(url)  # EFF101


async def a_kept_parameter(client: kept.Backend, url):
    client.get(url)  # EFF101
"#;

/// An annotation naming a class through a name that may hold another module is one candidate of
/// the value's class.
#[test]
fn an_annotation_read_through_an_import_name_bound_again_is_one_candidate() {
    let models = format!(
        "from typing import Generic, TypeVar\n\nT = TypeVar(\"T\")\n\n{IMPORTED_MODELS}\n\n\
         class Typed(Generic[T]):\n    def get(self, url):\n        time.sleep(1)\n"
    );
    check_marks(
        "annotations_bound_again_here",
        &[
            ("pkg/models.py", &models),
            ("pkg/remote.py", IMPORTED_REMOTE),
            ("pkg/here.py", ANNOTATED_HERE),
        ],
    );
    let once = ANNOTATED_HERE
        .replace("    switched = importlib", "    other = importlib")
        .replace(
            "import pkg.remote as fetched",
            "import pkg.models as fetched",
        )
        .replace("# EFF101 [heuristic]", "# EFF101");
    check_marks(
        "annotations_bound_once_here",
        &[("pkg/models.py", &models), ("pkg/here.py", &once)],
    );
}

/// A module reading a base and an annotation through an import name of `pkg.app`, which another
/// module binds again.
const READ_ELSEWHERE: &str = r#"import time

from pkg.app import backend, kept


class Mixed(backend.Backend):
    def send(self):
        time.sleep(1)


async def inherited(url):
    Mixed().get(url)  # EFF101 [heuristic]


async def defined_in_the_class():
    Mixed().send()  # EFF101


async def annotated(client: backend.Backend, url):
    client.get(url)  # EFF101 [heuristic]


async def kept_annotation(client: kept.Backend, url):
    client.get(url)  # EFF101
"#;

/// A helper handed the module binds the name through its parameter, also from a nested function:
/// the base and the annotation are one candidate each.
#[test]
fn a_base_read_through_a_name_a_helper_stores_into_is_one_candidate() {
    let stored = r#"import pkg.remote


def install(module):
    module.backend = pkg.remote


def main():
    from pkg import app

    def go():
        install(app)

    go()
"#;
    let app = "import pkg.models as backend\nimport pkg.models as kept\n";
    let files = |reader: &str, stores: &str, name: &str| {
        check_marks(
            name,
            &[
                ("pkg/models.py", IMPORTED_MODELS),
                ("pkg/remote.py", IMPORTED_REMOTE),
                ("pkg/app.py", app),
                ("pkg/patches.py", stores),
                ("pkg/reader.py", reader),
            ],
        );
    };
    files(READ_ELSEWHERE, stored, "base_past_a_helper_store");
    let exact = READ_ELSEWHERE.replace("# EFF101 [heuristic]", "# EFF101");
    files(&exact, "import pkg.remote\n", "base_past_no_store");
}

/// A submodule swapped on its package, read by its dotted name and by a from-import: a base and
/// an annotation read off it are one candidate, of a parameter, a local, a result, an attribute, a
/// global, an item, a class object or a type alias.
const SUBMODULE_BASES: &str = r#"import pkg.models
from pkg import models


class Dotted(pkg.models.Backend):
    async def load(self, url):
        super().get(url)  # EFF101 [heuristic]


class Imported(models.Backend):
    pass


async def through_the_package(url):
    Dotted().get(url)  # EFF101 [heuristic]


async def through_a_from_import(url):
    Imported().get(url)  # EFF101 [heuristic]


async def annotated(client: pkg.models.Backend, url):
    client.get(url)  # EFF101 [heuristic]


async def annotated_local(value, url):
    client: models.Backend = value
    client.get(url)  # EFF101 [heuristic]


def make(value) -> pkg.models.Backend:
    return value


async def annotated_result(value, url):
    make(value).get(url)  # EFF101 [heuristic]


class Holder:
    client: pkg.models.Backend

    def __init__(self, client, kept, taken: pkg.models.Backend, kind: type[models.Backend]):
        self.client = client
        self.kept: models.Backend = kept
        self.taken = taken
        self.made = make(kept)
        self.own = pkg.models.Backend()
        self.built = kind()

    async def annotated_attribute(self, url):
        self.client.get(url)  # EFF101 [heuristic]

    async def annotated_in_the_constructor(self, url):
        self.kept.get(url)  # EFF101 [heuristic]

    async def stored_parameter(self, url):
        self.taken.get(url)  # EFF101 [heuristic]

    async def stored_result(self, url):
        self.made.get(url)  # EFF101 [heuristic]

    async def stored_instance(self, url):
        self.own.get(url)  # EFF101 [heuristic]

    async def stored_instance_of_a_class_handed_in(self, url):
        self.built.get(url)  # EFF101 [heuristic]


def pick(value):
    return value


shared: pkg.models.Backend = pick(None)
chosen: type[pkg.models.Backend] = pick(None)
first: pkg.models.Backend = pkg.models.Backend()
second = pkg.models.Backend()


async def annotated_global(url):
    shared.get(url)  # EFF101 [heuristic]


async def annotated_class_global(url):
    chosen().get(url)  # EFF101 [heuristic]


async def made_globals(url):
    first.get(url)  # EFF101 [heuristic]
    second.get(url)  # EFF101 [heuristic]


async def annotated_item(clients: list[pkg.models.Backend], url):
    for client in clients:
        client.get(url)  # EFF101 [heuristic]


async def annotated_class(kind: type[models.Backend], url):
    kind().get(url)  # EFF101 [heuristic]


Remote = pkg.models.Backend


async def annotated_alias(client: Remote, url):
    client.get(url)  # EFF101 [heuristic]


class Aliased(Remote):
    pass


async def through_an_alias(url):
    Aliased().get(url)  # EFF101 [heuristic]


async def made_through_an_alias(url):
    Remote().get(url)  # EFF101 [heuristic]


async def declared_alias(client: pkg.models.Transport, url):
    client.get(url)  # EFF101 [heuristic]


async def alias_of_an_alias(client: models.Again, url):
    client.get(url)  # EFF101 [heuristic]


async def type_statement(client: pkg.models.Stated, url):
    client.get(url)  # EFF101 [heuristic]


async def alias_of_a_union(client: pkg.models.Maybe, url):
    if client is not None:
        client.get(url)  # EFF101 [heuristic]


async def alias_in_a_union(client: pkg.models.Transport | None, url):
    if client is not None:
        client.get(url)  # EFF101 [heuristic]


async def alias_of_a_list(clients: pkg.models.Many, url):
    for client in clients:
        client.get(url)  # EFF101 [heuristic]


async def alias_in_a_list(clients: list[pkg.models.Transport], url):
    for client in clients:
        client.get(url)  # EFF101 [heuristic]


def make_alias(value) -> pkg.models.Transport:
    return value


class Keeper:
    client: pkg.models.Transport

    async def alias_of_an_attribute(self, url):
        self.client.get(url)  # EFF101 [heuristic]


async def alias_of_a_result(value, url):
    make_alias(value).get(url)  # EFF101 [heuristic]
"#;

/// A module importing the class from the submodule itself reads the class, also beside reads of
/// the swapped submodule.
#[test]
fn a_base_read_off_a_swapped_submodule_is_one_candidate() {
    let direct = r#"import collections.abc

import pkg.models
from pkg.models import Backend, Group, Maybe, Transport

Named = Backend
Nested = Group.Inner
Dotting = pkg.models.Backend


class Direct(Backend):
    pass


class Dotted(pkg.models.Backend):
    pass


async def through_the_submodule(url):
    Direct().get(url)  # EFF101


async def through_the_package(url):
    Dotted().get(url)  # EFF101 [heuristic]


async def through_an_import_in_the_function(url):
    from pkg.models import Backend as Here

    class Local(Here):
        pass

    Local().get(url)  # EFF101


async def annotated(client: Backend, url):
    client.get(url)  # EFF101


async def annotated_off_the_package(client: pkg.models.Backend, url):
    client.get(url)  # EFF101 [heuristic]


def make(value) -> Backend:
    return value


async def annotated_result(value, url):
    make(value).get(url)  # EFF101


class Holder:
    client: Backend

    def __init__(self, client, taken: Backend):
        self.client = client
        self.taken = taken
        self.own = Backend()

    async def annotated_attribute(self, url):
        self.client.get(url)  # EFF101

    async def stored_parameter(self, url):
        self.taken.get(url)  # EFF101

    async def stored_instance(self, url):
        self.own.get(url)  # EFF101


shared: Backend = make(None)
first = Backend()


async def annotated_global(url):
    shared.get(url)  # EFF101


async def made_global(url):
    first.get(url)  # EFF101


async def made_through_an_alias(url):
    Named().get(url)  # EFF101
    Nested().get(url)  # EFF101
    Dotting().get(url)  # EFF101 [heuristic]


async def annotated_item(clients: collections.abc.Iterable[Backend], url):
    for client in clients:
        client.get(url)  # EFF101


async def annotated_alias(client: Named, url):
    client.get(url)  # EFF101


async def declared_alias(client: Transport, url):
    client.get(url)  # EFF101


async def alias_of_a_union(client: Maybe, url):
    if client is not None:
        client.get(url)  # EFF101
"#;
    let nested = "\n\nclass Group:\n    class Inner:\n        def get(self, url):\n            time.sleep(1)\n\n\nTransport: TypeAlias = Backend\nAgain: TypeAlias = Transport\nMaybe: TypeAlias = Backend | None\nMany: TypeAlias = list[Backend]\ntype Stated = Backend\n";
    let models = ["from typing import TypeAlias\n", IMPORTED_MODELS, nested].concat();
    let files = |reader: &str, direct: &str, swap: &str, name: &str| {
        check_marks(
            name,
            &[
                ("pkg/models.py", &models),
                ("pkg/remote.py", IMPORTED_REMOTE),
                ("pkg/swap.py", swap),
                ("pkg/reader.py", reader),
                ("pkg/direct.py", direct),
            ],
        );
    };
    let swap = "import pkg.models\nfrom pkg import remote\n\npkg.models = remote\n";
    files(SUBMODULE_BASES, direct, swap, "submodule_bases_swapped");
    let exact = |text: &str| text.replace("# EFF101 [heuristic]", "# EFF101");
    let (reader, direct) = (exact(SUBMODULE_BASES), exact(direct));
    files(
        &reader,
        &direct,
        "import pkg.models\n",
        "submodule_bases_kept",
    );
}

const CACHED: &str = r#"from functools import lru_cache


@lru_cache
def fields(name):
    return [name, "id"]


@lru_cache
def kept(name):
    return [name, "id"]
"#;

const CACHED_PATCH: &str = r#"from pkg import cached


def fresh(name):
    return [name]


cached.fields = fresh
"#;

const CACHED_CALLS: &str = r#"from pkg import cached


def extended(name):
    result = cached.fields(name)
    result.append("extra")  # MUT114 heuristic
    return result


def extended_kept(name):
    result = cached.kept(name)
    result.append("extra")  # MUT114 exact
    return result
"#;

/// The changed list is not established to be what the cached function returned once another
/// module binds the function's name to another one.
#[test]
fn a_cached_function_bound_again_hands_out_no_established_result() {
    check_marks(
        "rebound_cached",
        &[
            ("pkg/cached.py", CACHED),
            ("pkg/patches.py", CACHED_PATCH),
            ("pkg/app.py", CACHED_CALLS),
        ],
    );
}

const MARKED: &str = r#"import functools
import time
import typing
import typing as t
from typing import final, override

import typing_extensions


def traced(fn):
    @functools.wraps(fn)
    def wrapper(*args, **kwargs):
        return fn(*args, **kwargs)

    return wrapper


class Base:
    def renew(self) -> None:
        return None

    def rotate(self) -> None:
        return None

    def revoke(self) -> None:
        return None

    def refresh(self) -> None:
        return None

    def reset(self) -> None:
        return None

    def rows(self, key: str) -> list[str]:
        return []


class Client(Base):
    @final
    def fetch(self) -> None:
        time.sleep(1)

    @typing.final
    def fetch_typing(self) -> None:
        time.sleep(1)

    @typing_extensions.final
    def fetch_extensions(self) -> None:
        time.sleep(1)

    @t.final
    def fetch_alias(self) -> None:
        time.sleep(1)

    @override
    def renew(self) -> None:
        time.sleep(1)

    @typing.override
    def rotate(self) -> None:
        time.sleep(1)

    @typing_extensions.override
    def revoke(self) -> None:
        time.sleep(1)

    @t.override
    def refresh(self) -> None:
        time.sleep(1)

    @final
    @override
    def reset(self) -> None:
        time.sleep(1)

    @final
    @classmethod
    def build(cls) -> None:
        time.sleep(1)

    @final
    @traced
    def traced_fetch(self) -> None:
        time.sleep(1)

    @override
    @functools.cache
    def rows(self, key: str) -> list[str]:
        return [key]

    @functools.lru_cache
    @typing_extensions.final
    def names(self, key: str) -> dict[str, int]:
        return {key: 1}

    @traced
    @functools.cache
    def tags(self, key: str) -> set[str]:
        return {key}


@final
class Sealed:
    def fetch(self) -> None:
        time.sleep(1)
"#;

const MARKED_CALLS: &str = r#"from pkg.marked import Client, Sealed


async def fetch(c: Client) -> None:
    c.fetch()  # EFF101
    c.fetch_typing()  # EFF101
    c.fetch_extensions()  # EFF101
    c.fetch_alias()  # EFF101


async def renew(c: Client) -> None:
    c.renew()  # EFF101
    c.rotate()  # EFF101
    c.revoke()  # EFF101
    c.refresh()  # EFF101
    c.reset()  # EFF101


async def build() -> None:
    Client.build()  # EFF101


async def traced_fetch(c: Client) -> None:
    c.traced_fetch()  # EFF101


async def sealed(s: Sealed) -> None:
    s.fetch()  # EFF101
    Sealed().fetch()  # EFF101


def cached(c: Client) -> None:
    c.rows("a").append("b")  # MUT114 exact
    c.names("a")["b"] = 2  # MUT114 exact
    c.tags("a").add("b")  # MUT114 not cached
"#;

/// `typing.final` and `typing.override` (also of `typing_extensions`, and through a module
/// alias) only set `__final__` or `__override__` on what they are handed and return it: on a
/// method, a class method, a class, beside each other, and beside a `functools` cache, the call
/// runs the function as defined and the cache keeps its results. No rule reports the attribute
/// they set.
#[test]
fn final_and_override_return_what_they_decorate() {
    let files = [("pkg/marked.py", MARKED), ("pkg/app.py", MARKED_CALLS)];
    let p = Project::new("final_override");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    assert_eq!(reported(&p), marked(&files));
    let (code, stdout, stderr) = p.check(&["--select", "ALL", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let rules: Vec<&str> = diags
        .iter()
        .map(|d| d["rule_code"].as_str().unwrap())
        .collect();
    assert!(
        rules.iter().all(|r| ["EFF101", "MUT114"].contains(r)),
        "{stdout}"
    );
}

const WRAPPERS: &str = r#"import functools


def final(fn):
    @functools.wraps(fn)
    def run(*args, **kwargs):
        return None

    return run


override = final
property = final
"#;

const OWN_DECORATORS: &str = r#"import functools
import time
from typing import final as sealed


def replace(fn):
    @functools.wraps(fn)
    def run(*args, **kwargs):
        return None

    return run


def final(fn):
    return replace(fn)


def override(fn):
    return replace(fn)


def staticmethod(fn):
    return replace(fn)


def property(fn):
    return replace(fn)


class Own:
    @final
    def fetch(self) -> None:
        time.sleep(1)

    @sealed
    def fetch_sealed(self) -> None:
        time.sleep(1)

    @staticmethod
    def pause() -> None:
        time.sleep(1)

    @property
    def value(self) -> int:
        time.sleep(1)
        return 1

    @override
    @functools.cache
    def rows(self, key: str) -> list[str]:
        return [key]
"#;

const OTHER_DECORATORS: &str = r#"import time

from pkg.wrappers import final, override, property


class Base:
    def renew(self) -> None:
        return None


class Other(Base):
    @final
    def fetch(self) -> None:
        time.sleep(1)

    @override
    def renew(self) -> None:
        time.sleep(1)

    @property
    def value(self) -> int:
        time.sleep(1)
        return 1
"#;

const SHADOWED_CALLS: &str = r#"from pkg.other import Other
from pkg.own import Own


async def own(o: Own) -> int:
    o.fetch()  # EFF101 [heuristic] decorated
    o.fetch_sealed()  # EFF101
    Own.pause()  # EFF101 [heuristic] decorated
    return o.value


async def other(o: Other) -> int:
    o.fetch()  # EFF101 [heuristic] decorated
    o.renew()  # EFF101 [heuristic] decorated
    return o.value


def cached(o: Own) -> None:
    o.rows("a").append("b")  # MUT114 not cached
"#;

/// A decorator is the object its name is bound to in the decorated function's module, not its
/// spelling: a `final`, `override`, `staticmethod`, or `property` the module defines, or one
/// imported from another module, may replace the function (here each returns a wrapper that
/// runs nothing), so a call of it or a read of the attribute keeps none of the function's
/// facts, and a cache below it keeps no result. `typing.final` imported under another name
/// keeps them.
#[test]
fn a_decorator_is_known_by_what_its_name_is_bound_to() {
    check_marks(
        "shadowed_decorators",
        &[
            ("pkg/wrappers.py", WRAPPERS),
            ("pkg/own.py", OWN_DECORATORS),
            ("pkg/other.py", OTHER_DECORATORS),
            ("pkg/app.py", SHADOWED_CALLS),
        ],
    );
}

const SETTINGS: &str = "PAUSE = 0\nQUIET = 0\n";

const SETTINGS_PATCH: &str = "from pkg import settings\n\nsetattr(settings, \"PAUSE\", 5)\n";

const PAUSES: &str = r#"import time

from pkg import settings


async def paused():
    time.sleep(settings.PAUSE)  # EFF101


async def quiet():
    time.sleep(settings.QUIET)
"#;

/// `setattr` with a string literal binds a module constant again as a store by name does: the
/// pause is no longer the constant `0`, and an argument heki cannot evaluate waits (R6).
#[test]
fn a_constant_set_through_setattr_is_no_constant() {
    check_marks(
        "rebound_constant",
        &[
            ("pkg/settings.py", SETTINGS),
            ("pkg/patches.py", SETTINGS_PATCH),
            ("pkg/app.py", PAUSES),
        ],
    );
}

/// A local bound once to a bound method (`execute = conn.execute`, `getattr(conn, "execute")`)
/// or to a `functools.partial` object is the method of that receiver, or the function, on every
/// path: calling it runs what calling the method or the function runs, exactly when that call
/// would. A `getattr` with a default may give the default, and a local bound on a branch, or to
/// a method of a receiver heki does not know, is no exact target.
#[test]
fn a_callable_held_in_a_local_is_what_it_holds() {
    check_marks("held_callables", &[("pkg/held.py", HELD)]);
}

const HELD: &str = r#"import functools
import sqlite3
import time

conn = sqlite3.connect("app.db")
other = sqlite3.connect("other.db")


class Box:
    def work(self) -> None:
        time.sleep(1)


class Base:
    def work(self) -> None:
        time.sleep(1)


class Quiet(Base):
    def work(self) -> None:
        return None


async def direct() -> object:
    return conn.execute("SELECT 1")  # EFF101


async def held() -> object:
    execute = conn.execute
    return execute("SELECT 1")  # EFF101


async def held_fetch() -> object:
    cur = conn.execute("SELECT 1")  # EFF101
    fetch = cur.fetchone
    return fetch()  # EFF101


async def through_getattr() -> object:
    return getattr(conn, "execute")("SELECT 1")  # EFF101


async def through_getattr_with_a_default() -> object:
    return getattr(conn, "execute", None)("SELECT 1")  # EFF101 [heuristic]


async def through_partial() -> None:
    nap = functools.partial(time.sleep, 1)
    nap()  # EFF101


async def project_method(box: Box) -> None:
    work = box.work
    work()  # EFF101


async def overridden(base: Base) -> None:
    work = base.work
    work()  # EFF101 [heuristic] either


async def rebound_on_a_branch(flag: bool) -> object:
    execute = conn.execute
    if flag:
        execute = other.execute
    return execute("SELECT 1")  # EFF101 [heuristic]


async def unknown_receiver(db) -> object:
    execute = db.execute
    return execute("SELECT 1")
"#;

/// A local read with `getattr(obj, "name", None)` of an attribute heki cannot type holds no type
/// yet, so what a test for `None` makes after it is the whole value, as where the attribute is
/// not read at all: the connection a thread-local stores when it has none, queried after the
/// branch, and the object a `getattr(...) or Make()` stores in a field no other store types.
#[test]
fn a_getattr_with_a_none_default_of_an_untyped_attribute_leaves_the_object_made_after_it() {
    check_marks(
        "held_getattr_none_default",
        &[
            ("pkg/lazy_conn.py", LAZY_CONNECTION),
            ("pkg/keys.py", GETATTR_OR_MADE),
        ],
    );
}

const LAZY_CONNECTION: &str = r#"import sqlite3
import threading

_local = threading.local()


async def made_when_unset() -> object:
    db = getattr(_local, "conn", None)
    if db is None:
        db = _local.conn = sqlite3.connect("app.db")  # EFF101
    return db.execute("SELECT 1")  # EFF101
"#;

const GETATTR_OR_MADE: &str = r#"import time


class AutoKey:
    def check(self, keyid: str) -> None:
        time.sleep(1)


class Keys:
    async def run(self, keyid: str) -> None:
        self.auto_key.check(keyid)  # EFF101


class Channel:
    def __init__(self, auto_key) -> None:
        self.auto_key = auto_key

    async def handle(self, keyid: str) -> None:
        keys = Keys.__new__(Keys)
        keys.auto_key = getattr(self, "auto_key", None) or AutoKey()
        await keys.run(keyid)
"#;

/// Classes and functions whose names their own module or another module binds again, after
/// their statements: by calls (`Made = make()`, `build = by_hand(build)`), by star imports of a
/// project module defining the name (`Base`), of one importing it from here (`Same`, the same
/// object), and of a module heki does not read (`Open`), by `globals()` (`Swapped`), and by
/// stores in another module (`Patched`, `Kept.stored`).
const REBOUND_CLASSES: &str = r#"import dataclasses
import time


class Base:
    def method(self):
        time.sleep(1)

    @classmethod
    def create(cls) -> "Base":
        return cls()


class Kept:
    def method(self):
        time.sleep(1)

    @classmethod
    def create(cls) -> "Kept":
        return cls()

    @classmethod
    def stored(cls) -> "Kept":
        return cls()


class Same:
    def method(self):
        time.sleep(1)


class Made:
    def method(self):
        time.sleep(1)


class Patched:
    def method(self):
        time.sleep(1)


@dataclasses.dataclass(frozen=True)
class Record:
    item: Kept

    def method(self):
        time.sleep(1)


@dataclasses.dataclass(frozen=True)
class KeptRecord:
    item: Kept

    def method(self):
        time.sleep(1)


def make():
    return object


def build() -> Kept:
    return Kept()


def built() -> Kept:
    return Kept()


def by_hand(f):
    return f


Made = make()
Record = make()
build = by_hand(build)

from pkg.compat import *
from pkg.again import *
"#;

/// `pkg._speedups`, a compiled module heki does not read, may bind any name.
const REBOUND_CLASSES_ACCEL: &str = r#"import time


class Open:
    def method(self):
        time.sleep(1)


try:
    from pkg._speedups import *
except ImportError:
    pass
"#;

const REBOUND_CLASSES_COMPAT: &str = r#"class Base:
    def method(self):
        return None
"#;

const REBOUND_CLASSES_AGAIN: &str = r#"from pkg.model import Same

__all__ = ["Same"]
"#;

const REBOUND_CLASSES_PATCHES: &str = r#"from pkg import model


def fast():
    return None


model.Patched = fast
model.Kept.stored = classmethod(fast)
"#;

const REBOUND_CLASSES_SWAPPED: &str = r#"import sys
import time


class Swapped:
    def method(self):
        time.sleep(1)


globals()[sys.argv[1]] = object
"#;

const REBOUND_CLASS_CALLS: &str = r#"from pkg import accel, model, swapped


async def star():
    model.Base().method()  # EFF101 [heuristic] either


async def star_created():
    model.Base.create().method()


async def same():
    model.Same().method()  # EFF101


async def made():
    model.Made().method()


async def patched():
    model.Patched().method()


async def open_star():
    accel.Open().method()


async def record():
    model.Record(model.Kept()).method()


async def kept_record():
    model.KeptRecord(model.Kept()).method()  # EFF101


async def built_by_hand():
    model.build().method()


async def kept():
    model.Kept().method()  # EFF101


async def kept_created():
    model.Kept.create().method()  # EFF101


async def stored_created():
    model.Kept.stored().method()


async def kept_built():
    model.built().method()  # EFF101


async def swapped_class():
    swapped.Swapped().method()
"#;

/// A call of a name that may hold another object than its definition gives what calling each
/// object it may hold gives (`ProjectDecls::name_holds`): an instance of either class where a
/// star import binds the name to another project class (the method may run either's), and no
/// known value where it may be an object heki cannot name, so the method called on the result
/// is no definition's. A member call on such a class name, and on a member another module
/// stores, gives no known value either; the names nothing binds again keep their reports.
#[test]
fn a_call_of_a_name_bound_again_gives_what_each_binding_gives() {
    check_marks(
        "rebound_class_calls",
        &[
            ("pkg/model.py", REBOUND_CLASSES),
            ("pkg/accel.py", REBOUND_CLASSES_ACCEL),
            ("pkg/compat.py", REBOUND_CLASSES_COMPAT),
            ("pkg/again.py", REBOUND_CLASSES_AGAIN),
            ("pkg/patches.py", REBOUND_CLASSES_PATCHES),
            ("pkg/swapped.py", REBOUND_CLASSES_SWAPPED),
            ("pkg/app.py", REBOUND_CLASS_CALLS),
        ],
    );
}

/// `Base`, which another module binds again (`model.Base = make()`), and the class objects of
/// it that values hold by their types: `cls` in a class method and an attribute declared
/// `type[Base]`.
const REBOUND_CLASS_OBJECTS: &str = r#"import time


class Base:
    def method(self):
        time.sleep(1)

    @classmethod
    async def spawn(cls):
        cls().method()  # EFF101


class Holder:
    def __init__(self, factory: type[Base]) -> None:
        self.factory = factory

    async def run(self):
        self.factory().method()  # EFF101
"#;

const REBOUND_CLASS_OBJECTS_PATCHES: &str = r#"from pkg import model


def make():
    return object


model.Base = make()
"#;

const REBOUND_CLASS_OBJECT_CALLS: &str = r#"from pkg import model


async def typed(factory: type[model.Base]):
    factory().method()  # EFF101


async def direct():
    model.Base().method()
"#;

/// A call of a class object a value holds by its type (`cls()`, a parameter or an attribute
/// declared `type[Base]`) reads no name, so what another module binds the class's name to
/// leaves the instance it makes, an instance of the class or a subclass; a call through the
/// name itself (`model.Base()`) gives what the name may hold.
#[test]
fn a_call_of_a_class_object_held_by_its_type_reads_no_name() {
    check_marks(
        "rebound_class_objects",
        &[
            ("pkg/model.py", REBOUND_CLASS_OBJECTS),
            ("pkg/patches.py", REBOUND_CLASS_OBJECTS_PATCHES),
            ("pkg/app.py", REBOUND_CLASS_OBJECT_CALLS),
        ],
    );
}

/// `Base`, and the ways a value comes to hold either the class object a parameter holds by its
/// type or what a read of the class's name gives: `or`, a branch, and a cell a nested function
/// reads.
const JOINED_CLASS_MODEL: &str = r#"import time


class Base:
    def method(self):
        time.sleep(1)
"#;

const JOINED_CLASS_CALLS: &str = r#"from pkg import model
from pkg.model import Base


async def either(factory: type[Base] | None = None):
    cls = factory or Base
    cls().method()  # EFF101


async def branched(factory: type[model.Base] | None = None):
    if factory is None:
        factory = model.Base
    factory().method()  # EFF101


async def nested(factory: type[Base] | None = None):
    cls = factory
    if cls is None:
        cls = Base

    async def run():
        cls().method()  # EFF101

    await run()
"#;

const JOINED_CLASS_STORE: &str = r#"from pkg import model


def make():
    return object


model.Base = make()
"#;

const JOINED_CLASS_MODEL_REBOUND: &str = r#"import time


class Base:
    def method(self):
        time.sleep(1)


def make():
    return object


Base = make()
"#;

/// A value that is either a class object held by its type or a read of the class's name is
/// that class object only while the name holds the class: with nothing binding `Base` again,
/// or only a test module, the method called on what it makes is `Base.method`; where another
/// module or the class's own module binds the name again, the read may give another object,
/// and the method called is no definition's.
#[test]
fn a_class_object_joined_with_a_read_of_its_name_keeps_what_the_name_holds() {
    check_marks(
        "joined_class_unbound",
        &[
            ("pkg/model.py", JOINED_CLASS_MODEL),
            ("pkg/app.py", JOINED_CLASS_CALLS),
        ],
    );
    check_marks(
        "joined_class_bound_in_tests",
        &[
            ("pkg/model.py", JOINED_CLASS_MODEL),
            ("pkg/app.py", JOINED_CLASS_CALLS),
            ("tests/test_model.py", JOINED_CLASS_STORE),
        ],
    );
    let unmarked = JOINED_CLASS_CALLS.replace("  # EFF101", "");
    check_marks(
        "joined_class_stored_elsewhere",
        &[
            ("pkg/model.py", JOINED_CLASS_MODEL),
            ("pkg/patches.py", JOINED_CLASS_STORE),
            ("pkg/app.py", &unmarked),
        ],
    );
    check_marks(
        "joined_class_bound_again",
        &[
            ("pkg/model.py", JOINED_CLASS_MODEL_REBOUND),
            ("pkg/app.py", &unmarked),
        ],
    );
}

/// The same joins with the read of the class's name first: the class object is still what the
/// value holds while nothing binds the name again.
const JOINED_NAME_FIRST_CALLS: &str = r#"from pkg import model
from pkg.model import Base


async def either(factory: type[Base] | None = None):
    cls = Base or factory
    cls().method()  # EFF101


async def branched(factory: type[model.Base]):
    cls = model.Base
    if factory is not None:
        cls = factory
    cls().method()  # EFF101


async def nested(factory: type[Base]):
    cls = Base
    if factory is not None:
        cls = factory

    async def run():
        cls().method()  # EFF101

    await run()
"#;

#[test]
fn a_read_of_a_class_name_joined_with_its_class_object_keeps_the_class_object() {
    check_marks(
        "joined_name_first_unbound",
        &[
            ("pkg/model.py", JOINED_CLASS_MODEL),
            ("pkg/app.py", JOINED_NAME_FIRST_CALLS),
        ],
    );
}

/// What contracts judge on a value annotated with a class read through `backend`.
const CONTRACTS_HERE: &str = r#"import copy
import dataclasses
import importlib
import os

import pkg.models as backend
from pkg import holders

if os.environ.get("BACKEND"):
    backend = importlib.import_module(os.environ["BACKEND"])


def write(order: backend.Order):
    order.total = 1  # MUT201


def write_local(value):
    order: backend.Order = value
    order.total = 1  # MUT201


def write_to_the_class(order: backend.Order):
    type(order).total = 1  # MUT201


def write_to_a_class_object(cls: type[backend.Order]):
    cls.total = 1  # MUT201


def read(order: backend.Order):
    return order.rows  # MUT203


def call(order: backend.Order):
    order.add()  # MUT204


def construct(order: backend.Order):
    return type(order)()  # MUT204


def construct_a_class_object(cls: type[backend.Order]):
    return cls()  # MUT204


def allocate(order: backend.Order):
    return type(order).__new__(type(order))  # MUT204


def duplicate(order: backend.Order):
    return copy.copy(order)  # MUT204


def fill(order: backend.Order):
    copied = copy.copy(order)  # MUT204
    copied.total = 1
    made = type(order)()  # MUT204
    made.total = 1


def fill_made_by_name():
    made = backend.Order()  # MUT204
    made.total = 1


class Holder:
    def __init__(self):
        self.order = backend.Order()  # MUT204

    def write(self):
        self.order.total = 1  # once MUT201


def write_a_value(orders: dict[str, backend.Order]):
    order = orders.get("a")
    order.total = 1  # MUT201


def rename(order: backend.Order):
    return dataclasses.replace(order, total=1)  # MUT204


class Child(backend.Holder):
    def write_own(self):
        super().get().total = 1  # MUT201


def write_past_a_base(holder: Child):
    holder.get().total = 1  # MUT201


def write_each_past_a_base(holder: Child):
    for order in holder:
        order.total = 1  # MUT205


def write_by_pattern(holder: backend.Holder):
    match holder.table():
        case {"k": order}:
            order.total = 1  # MUT201
    match holder.each():
        case [order]:
            order.total = 1  # MUT201


def write_of_two_statements(holder: holders.Two):
    holder.get().total = 1


def write_of_a_stored_method(holder: holders.Stored):
    holder.get().total = 1
    holder.kept().total = 1  # MUT201


def write_of_assigned_bases(holder: holders.Based):
    holder.get().total = 1  # MUT201


def read_and_call_of_two_statements(holder: holders.Two):
    order = holder.get()
    order.add()  # MUT204
    return order.rows
"#;

/// The classes whose `get` may be another function than the one heki reads: of two `class`
/// statements, of a method a store replaces, of assigned bases.
const CONTRACTS_HOLDERS: &str = r#"import sys

from pkg.models import Holder, Order

if sys.platform == "win32":

    class Two:
        def get(self):
            return None

else:

    class Two(Holder):
        def get(self) -> Order:
            return self.order


class Stored(Holder):
    def get(self) -> Order:
        return self.order

    def kept(self) -> Order:
        return self.order


class Based(Holder):
    pass


def swap(other):
    Stored.get = other
    Based.__bases__ = (other,)
"#;

/// A contract reports what it reports where the name is bound once: the class an annotation names
/// through the name, or a base read through it, is still a candidate. It reports nothing of an
/// object made by calling the name (`once`), nor of what a method that may be another one gives.
#[test]
fn contracts_judge_a_value_of_one_candidate() {
    let once = CONTRACTS_HERE.replace("    backend = importlib", "    other = importlib");
    for (name, here) in [("again", CONTRACTS_HERE), ("once", &once)] {
        let p = Project::new(&format!("contracts_bound_{name}_here"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT2\"]\n\n\
             [[tool.heki.write-owners]]\nname = \"totals\"\ntargets = [\"pkg.models.Order.total\"]\n\
             allowed-writers = [\"pkg.owner.*\"]\n\n\
             [[tool.heki.read-owners]]\nname = \"rows\"\ntargets = [\"pkg.models.Order.rows\"]\n\
             forbidden-readers = [\"pkg.here.*\"]\n\n\
             [[tool.heki.call-owners]]\nname = \"orders\"\n\
             targets = [\"pkg.models.Order\", \"pkg.models.Order.add\"]\n\
             allowed-callers = [\"pkg.owner.*\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/owner.py", "")
        .write(
            "pkg/models.py",
            "import dataclasses\n\n\n@dataclasses.dataclass\nclass Order:\n    total: int = 0\n    \
             rows: list = dataclasses.field(default_factory=list)\n\n    def add(self):\n        \
             return 1\n\n\nclass Holder:\n    def __init__(self, order: Order):\n        \
             self.order = order\n\n    def get(self) -> Order:\n        return self.order\n\n    \
             def __iter__(self):\n        yield self.order\n\n    \
             def table(self) -> dict[str, Order]:\n        return {\"k\": self.order}\n\n    \
             def each(self) -> list[Order]:\n        return [self.order]\n",
        )
        .write("pkg/holders.py", CONTRACTS_HOLDERS)
        .write("pkg/here.py", here);
        let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let mut found: Vec<_> = (found.iter())
            .map(|d| {
                (
                    d["line"].as_u64().unwrap(),
                    d["rule_code"].as_str().unwrap(),
                )
            })
            .collect();
        found.sort_unstable();
        let marked: Vec<_> = (1..)
            .zip(here.lines())
            .filter_map(|(i, line)| Some((i, line.split_once("# ")?.1)))
            .filter(|(_, mark)| name == "once" || !mark.starts_with("once "))
            .map(|(i, mark)| (i, mark.trim_start_matches("once ")))
            .collect();
        assert_eq!(found, marked, "{name}");
    }
}

/// Ordinary instance fields named `__code__` or `__bases__` retain field typing for write-owners
/// contracts and ordinary rebinding tracking.
#[test]
fn ordinary_instance_fields_named_code_or_bases_keep_typing_and_contracts() {
    let p = Project::new("ordinary_code_bases_fields");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"EFF101\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"state\"\ntargets = [\"pkg.app.State.flag\"]\n\
         allowed-writers = [\"pkg.owner.*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/owner.py", "")
    .write(
        "pkg/app.py",
        "import time\n\n\n\
         class State:\n    def __init__(self) -> None:\n        self.flag = False\n\n\n\
         class Wrapper:\n    def __init__(self) -> None:\n        self.__code__ = State()\n        self.__bases__ = State()\n\n    \
         def mutate(self) -> None:\n        setattr(self.__code__, \"flag\", True)\n        setattr(self.__bases__, \"flag\", True)\n\n\n\
         class CallbackHolder:\n    def __init__(self) -> None:\n        self.__code__ = self._slow\n\n    \
         def _slow(self) -> None:\n        time.sleep(1)\n\n    \
         def swap(self) -> None:\n        self.__code__ = lambda: None\n\n    \
         async def run(self) -> None:\n        self.__code__()\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut mut201_lines: Vec<u64> = found
        .iter()
        .filter(|d| d["rule_code"] == "MUT201")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    mut201_lines.sort_unstable();
    assert_eq!(mut201_lines, vec![15, 16], "{stdout}");
    assert!(
        found.iter().all(|d| d["rule_code"] != "EFF101"),
        "rebound instance field `__code__` must not produce an exact EFF101: {stdout}"
    );
}

/// A class constructed under a copy of its name is the class the copied name is bound to once.
/// One a function binds again before the copy is taken may give another class.
#[test]
fn a_class_made_under_a_copy_of_its_name_is_exact_where_each_name_is_bound_once() {
    const JOBS: &str = r#"import time


class Job:
    def run(self):
        time.sleep(1)


class Quiet(Job):
    def run(self):
        return None


Held = Job
Kept = Held
Current = Job


def swap():
    global Current
    Current = Quiet


swap()
Taken = Current


async def here():
    Kept().run()  # exact EFF101


async def taken_here():
    Taken().run()  # heuristic EFF101
"#;
    const USE: &str = r#"from app.jobs import Kept, Taken


async def imported():
    Kept().run()  # exact EFF101


async def taken_imported():
    Taken().run()  # heuristic EFF101
"#;
    common::check_tiers(
        "rebound_class_copies",
        "EFF101",
        &[("app/jobs.py", JOBS), ("app/use.py", USE)],
    );
}
