//! Modules reached by value, end to end through the real binary: `importlib.import_module` with
//! a constant name gives that module (a relative name anchored at a constant package or the
//! module's own `__package__`), `__import__("a.b")` the package `a` (the module `a.b` with names
//! to take), `sys.modules["m"]` the module `m`, and `getattr(m, "name")` what `m.name` gives:
//! the calls on such values resolve, as calls on an imported module do.

mod common;

use common::Project;
use serde_json::Value;

/// `heki check --output-format json`: the `EFF101` reports, each as `path:line qualname`.
fn blocking(p: &Project) -> Vec<String> {
    let (code, out, err) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    let all: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    (all.iter())
        .filter(|d| d["rule_code"] == "EFF101")
        .map(|d| {
            format!(
                "{}:{} {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["qualname"].as_str().unwrap()
            )
        })
        .collect()
}

/// A project with `pkg/slow.py`, whose `wait` sleeps, and `app/run.py` holding `source`.
fn project(name: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n",
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/slow.py",
        "import time\n\n\ndef wait():\n    time.sleep(1)\n",
    );
    p.write("app/__init__.py", "");
    p.write("app/run.py", source);
    p
}

/// The forms of the issue: each call on the value runs `time.sleep`.
#[test]
fn calls_on_a_module_value_resolve() {
    let p = project(
        "module_values_forms",
        r#"import importlib
import sys
import time
from importlib import import_module


async def direct():
    time.sleep(1)


async def by_import_module():
    importlib.import_module("time").sleep(1)


async def bound_first():
    t = import_module("time")
    t.sleep(1)


async def by_dunder():
    t = __import__("time")
    t.sleep(1)


async def by_dunder_at_once():
    __import__("time").sleep(1)


async def by_sys_modules():
    sys.modules["time"].sleep(1)


async def by_getattr():
    getattr(importlib.import_module("time"), "sleep")(1)


async def project_module():
    importlib.import_module("pkg.slow").wait()
"#,
    );
    assert_eq!(
        blocking(&p),
        [
            "app/run.py:8 direct",
            "app/run.py:12 by_import_module",
            "app/run.py:17 bound_first",
            "app/run.py:22 by_dunder",
            "app/run.py:26 by_dunder_at_once",
            "app/run.py:30 by_sys_modules",
            "app/run.py:34 by_getattr",
            "app/run.py:38 project_module",
        ]
    );
}

/// A relative name anchored at a constant package or the module's own package, the package
/// `__import__` gives and the submodule read on it, the module named with names to take, and
/// `getattr` reading a submodule of a package.
#[test]
fn relative_names_packages_and_submodules() {
    let p = project(
        "module_values_packages",
        r#"import importlib
import pkg


async def anchored():
    importlib.import_module(".slow", "pkg").wait()


async def top_level_package():
    __import__("pkg.slow").slow.wait()


async def names_taken():
    __import__("pkg.slow", fromlist=["wait"]).wait()


async def no_names_taken():
    __import__("pkg.slow", None, None, [], 0).slow.wait()


async def submodule_by_getattr():
    getattr(pkg, "slow").wait()


async def held_names():
    names = ["wait"]
    __import__("pkg.slow", fromlist=names).wait()
"#,
    );
    p.write(
        "pkg/own.py",
        "import importlib\n\n\nasync def own_package():\n    importlib.import_module(\".slow\", __package__).wait()\n",
    );
    assert_eq!(
        blocking(&p),
        [
            "app/run.py:6 anchored",
            "app/run.py:10 top_level_package",
            "app/run.py:14 names_taken",
            "app/run.py:18 no_names_taken",
            "app/run.py:22 submodule_by_getattr",
            "app/run.py:27 held_names",
            "pkg/own.py:5 own_package",
        ]
    );
}

/// What heki cannot name stays unresolved: a name or package that is not constant, a `level`
/// other than `0`, names to take that are not constant or held in a list that changes before
/// the call, a key that is not constant, and the package `__import__` gives, which binds no
/// `wait`.
#[test]
fn values_heki_cannot_name_stay_unknown() {
    let p = project(
        "module_values_unknown",
        r#"import importlib
import sys


async def computed(name):
    importlib.import_module(name).sleep(1)


async def computed_package(package):
    importlib.import_module(".slow", package).wait()


async def relative_level():
    __import__("slow", None, None, (), 1).wait()


async def computed_names(names):
    __import__("pkg.slow", fromlist=names).wait()


async def computed_key(key):
    sys.modules[key].sleep(1)


async def package_only():
    __import__("pkg.slow").wait()


async def names_cleared():
    names = ["wait"]
    names.clear()
    __import__("pkg.slow", fromlist=names).wait()


async def names_added():
    names = []
    names.append("wait")
    __import__("pkg.slow", fromlist=names).slow.wait()
"#,
    );
    assert_eq!(blocking(&p), Vec::<String>::new());
}

/// Names to take that are `None` or a tuple: none takes the package, a tuple of names takes the
/// module, and a tuple unpacking an iterable could hold any.
#[test]
fn names_to_take_held_in_none_or_a_tuple() {
    let p = project(
        "module_values_tuple_names",
        r#"async def none_taken():
    __import__("pkg.slow", fromlist=None).slow.wait()


async def empty_tuple():
    __import__("pkg.slow", fromlist=()).slow.wait()


async def tuple_of_names():
    __import__("pkg.slow", fromlist=("wait",)).wait()


async def unpacked_tuple(names):
    __import__("pkg.slow", fromlist=(*names,)).slow.wait()
"#,
    );
    assert_eq!(
        blocking(&p),
        [
            "app/run.py:2 none_taken",
            "app/run.py:6 empty_tuple",
            "app/run.py:10 tuple_of_names",
        ]
    );
}

/// A list of names the call is not the only reader of stays unresolved when it is handed on
/// (returned, or merged with another list after the call), since the other reader may change it.
#[test]
fn names_handed_on_stay_unknown() {
    let p = project(
        "module_values_names_handed_on",
        r#"async def returned():
    names = []
    __import__("pkg.slow", fromlist=names).slow.wait()
    return names


async def merged(flag):
    names = []
    __import__("pkg.slow", fromlist=names).slow.wait()
    if flag:
        names = ["wait"]
    return len(names)


async def only_read_by_the_call():
    names = []
    __import__("pkg.slow", fromlist=names).slow.wait()
"#,
    );
    assert_eq!(blocking(&p), ["app/run.py:17 only_read_by_the_call"]);
}

/// A call that may pass the name or the names to take through `*` or `**` stays unresolved.
#[test]
fn unpacked_arguments_stay_unknown() {
    let p = project(
        "module_values_unpacked",
        r#"async def no_name():
    __import__().slow.wait()


async def starred_name(args):
    __import__(*args).slow.wait()


async def unpacked_names(rest):
    __import__("pkg.slow", level=0, **rest).wait()


async def starred_names(rest):
    __import__("pkg.slow", *rest, level=0).wait()
"#,
    );
    assert_eq!(blocking(&p), Vec::<String>::new());
}
