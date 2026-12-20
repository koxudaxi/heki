//! `IMP107` (`public-api-removed`) and the public interface `heki snapshot --write` records, end
//! to end through the real binary: each kind of report, the changes no call notices, and the
//! cases heki cannot decide, which stay silent.

mod common;

use common::Project;
use serde_json::Value;

/// A project distributing the package `pkg` (its `[project]` name).
fn package(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"pkg\"\n");
    p
}

fn write_snapshot(p: &Project) {
    let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 0, "{stderr}");
}

fn snapshot(p: &Project) -> Value {
    serde_json::from_str(&p.read(".heki-summary-snapshot.json")).unwrap()
}

/// The `IMP107` reports of a default `heki check`, as (path, line, target, message).
fn imp107(p: &Project, args: &[&str]) -> Vec<(String, u64, String, String)> {
    let mut all = vec!["check", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.heki(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .filter(|d| d["rule_code"] == "IMP107")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn targets(p: &Project) -> Vec<String> {
    imp107(p, &[]).into_iter().map(|(_, _, t, _)| t).collect()
}

const INIT: &str = "\
from pkg._impl import Client as Client, fetch as fetch
from pkg import util as util

__all__ = [\"Client\", \"fetch\", \"util\", \"VERSION\"]
VERSION = \"1\"
";

const IMPL: &str = "\
class _Base:
    def close(self):
        pass


class Client(_Base):
    retries = 3

    def __init__(self, url, *, timeout=None):
        self.url = url

    def get(self, path, params=None):
        return path

    def __repr__(self):
        return \"Client()\"


def fetch(url, /, method=\"GET\", *, headers=None):
    return url
";

const UTIL: &str = "def slugify(text, sep=\"-\"):\n    return text\n";

fn library() -> Project {
    let p = package("public_api");
    p.write("pkg/__init__.py", INIT)
        .write("pkg/_impl.py", IMPL)
        .write("pkg/util.py", UTIL);
    write_snapshot(&p);
    p
}

#[test]
fn the_snapshot_records_the_public_interface_of_the_distributed_package() {
    let p = library();
    let api = &snapshot(&p)["api"];
    assert_eq!(
        api["modules"],
        serde_json::json!({
            "pkg": ["Client", "VERSION", "fetch", "util"],
            "pkg.util": ["slugify"],
        })
    );
    assert_eq!(
        api["classes"]["pkg.Client"],
        serde_json::json!(["__init__", "__repr__", "close", "get", "retries", "url"])
    );
    assert_eq!(
        api["functions"],
        serde_json::json!({
            "pkg.Client.__init__": "(url, *, timeout=...)",
            "pkg.Client.__repr__": "()",
            "pkg.Client.close": "()",
            "pkg.Client.get": "(path, params=...)",
            "pkg.fetch": "(url, /, method=..., *, headers=...)",
            "pkg.util.slugify": "(text, sep=...)",
        })
    );
    // Without `MUT103` in the configuration, no effect summaries.
    assert!(snapshot(&p).get("functions").is_none());
    assert_eq!(imp107(&p, &[]), vec![]);
}

#[test]
fn a_module_gone_is_reported_at_the_package_above_it() {
    let p = library();
    std::fs::remove_file(p.dir.join("pkg/util.py")).unwrap();
    p.write(
        "pkg/__init__.py",
        &INIT
            .replace("from pkg import util as util\n", "")
            .replace(" \"util\",", ""),
    );
    let reports = imp107(&p, &[]);
    assert_eq!(
        reports
            .iter()
            .map(|(path, line, target, _)| (path.as_str(), *line, target.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("pkg/__init__.py", 1, "pkg.util"),
            ("pkg/__init__.py", 3, "pkg.util")
        ],
        "{reports:?}"
    );
    assert_eq!(
        reports[0].3,
        "the public module `pkg.util`, which the summary snapshot records, is gone"
    );
    assert_eq!(
        reports[1].3,
        "`pkg` no longer exports `util`, which the summary snapshot records"
    );
}

#[test]
fn a_name_the_module_stops_exporting_is_reported_at_its_all() {
    let p = library();
    p.write(
        "pkg/__init__.py",
        &INIT
            .replace(", \"VERSION\"]", "]")
            .replace("VERSION = \"1\"\n", ""),
    );
    assert_eq!(
        imp107(&p, &[]),
        vec![(
            "pkg/__init__.py".to_owned(),
            4,
            "pkg.VERSION".to_owned(),
            "`pkg` no longer exports `VERSION`, which the summary snapshot records".to_owned()
        )]
    );
}

#[test]
fn a_member_gone_is_reported_at_the_class_and_a_special_method_never() {
    let p = library();
    p.write(
        "pkg/_impl.py",
        &IMPL.replace("    retries = 3\n\n", "").replace(
            "    def __repr__(self):\n        return \"Client()\"\n",
            "    pass\n",
        ),
    );
    assert_eq!(
        imp107(&p, &[]),
        vec![(
            "pkg/_impl.py".to_owned(),
            6,
            "pkg.Client.retries".to_owned(),
            "`pkg.Client` no longer has the public member `retries`, which the summary snapshot \
             records"
                .to_owned()
        )]
    );
}

#[test]
fn a_call_the_recorded_parameters_took_that_fails_now_is_reported_at_the_def() {
    let p = library();
    p.write(
        "pkg/_impl.py",
        &IMPL
            .replace(
                "def get(self, path, params=None):",
                "def get(self, route, params):",
            )
            .replace(
                "def fetch(url, /, method=\"GET\", *, headers=None):",
                "def fetch(url, /, *, method=\"GET\", headers=None, retry):",
            ),
    );
    let reports = imp107(&p, &[]);
    assert_eq!(
        reports
            .iter()
            .map(|(path, line, target, _)| (path.as_str(), *line, target.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (
                "pkg/_impl.py",
                12,
                "pkg.Client.get|renamed:path:route,required:params"
            ),
            (
                "pkg/_impl.py",
                19,
                "pkg.fetch|keyword-only:method,added:retry"
            ),
        ],
        "{reports:?}"
    );
    assert_eq!(
        reports[0].3,
        "a call `pkg.Client.get(path, params=...)` took, as the summary snapshot records it, \
         fails or binds other parameters now: `path` was renamed `route`, `params` lost its \
         default"
    );
}

#[test]
fn each_change_a_call_notices_is_named_in_the_report() {
    let p = package("public_api_breaks");
    let before = "\
def drop(a, *, flag=None):
    pass


def pin(a, b):
    pass


def swap(a, b):
    pass


def narrow(a, b, /):
    pass


def spread(a, *rest):
    pass


def options(a, **extra):
    pass


def first(a=None, /):
    pass


def loose(a, b=None):
    pass
";
    p.write("pkg/__init__.py", before);
    write_snapshot(&p);
    assert_eq!(snapshot(&p)["api"]["functions"]["pkg.spread"], "(a, *rest)");
    p.write(
        "pkg/__init__.py",
        &before
            .replace("drop(a, *, flag=None)", "drop(a)")
            .replace("pin(a, b)", "pin(a, b, /)")
            .replace("swap(a, b)", "swap(b, a)")
            .replace("narrow(a, b, /)", "narrow(a, /, **kw)")
            .replace("spread(a, *rest)", "spread(a)")
            .replace("options(a, **extra)", "options(a)")
            .replace("first(a=None, /)", "first(a, /)")
            .replace("loose(a, b=None)", "loose(a, **kw)"),
    );
    let reports = imp107(&p, &[]);
    assert_eq!(
        reports.iter().map(|r| r.2.as_str()).collect::<Vec<_>>(),
        [
            "pkg.drop|removed:flag",
            "pkg.pin|positional-only:a,positional-only:b",
            "pkg.swap|moved:a,moved:b",
            "pkg.narrow|positions:1",
            "pkg.spread|removed:*rest",
            "pkg.options|removed:**extra",
            "pkg.first|required:a",
            "pkg.loose|positions:1",
        ],
        "{reports:?}"
    );
    let messages: Vec<&str> = (reports.iter())
        .map(|r| r.3.split(" now: ").nth(1).unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "`flag` was removed",
            "`a` is positional-only, `b` is positional-only",
            "`a` moved to another position, `b` moved to another position",
            "it takes at most 1 positional arguments",
            "`*rest` was removed",
            "`**extra` was removed",
            "`a` lost its default",
            "it takes at most 1 positional arguments",
        ]
    );
}

#[test]
fn a_stub_keeps_the_implementation_and_a_name_bound_to_several_objects_records_no_signature() {
    let p = package("public_api_stub");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/api.py",
            "def load(path, mode=\"r\"):\n    return path\n",
        )
        .write(
            "pkg/api.pyi",
            "def load(path: str, mode: str = ...) -> str: ...\n",
        )
        .write(
            "pkg/codec.py",
            "try:\n    from pkg._fast import read\nexcept ImportError:\n    \
             from pkg._slow import read\n\n__all__ = [\"read\"]\n",
        )
        .write("pkg/_fast.py", "def read(data):\n    return data\n")
        .write("pkg/_slow.py", "def read(data):\n    return data\n")
        .write("pkg/client.py", CLIENT)
        .write("pkg/_legacy.py", "class Client:\n    pass\n");
    write_snapshot(&p);
    // The implementation's parameters are recorded. `pkg.codec.read` is one of two functions,
    // and `pkg.client.Client` one of two classes, so their parameters are not.
    let functions = &snapshot(&p)["api"]["functions"];
    assert_eq!(
        functions,
        &serde_json::json!({"pkg.api.load": "(path, mode=...)"})
    );
    p.write("pkg/api.py", "def load(path, mode):\n    return path\n")
        .write("pkg/_fast.py", "def read(text):\n    return text\n")
        .write("pkg/client.py", &CLIENT.replace("path", "name"));
    assert_eq!(targets(&p), ["pkg.api.load|required:mode"]);
}

const CLIENT: &str = "\
import os


class Client:
    def read(self, path):
        pass


if os.environ.get(\"PKG_LEGACY\"):
    from pkg._legacy import Client
";

const Y: &str =
    "def g(path):\n    pass\n\n\nclass Reader:\n    def read(self, path):\n        pass\n";

#[test]
fn a_snapshot_written_over_part_of_the_project_keeps_the_interface_of_the_rest() {
    let p = package("public_api_part_write");
    p.write("pkg/__init__.py", "")
        .write("pkg/a/__init__.py", "")
        .write("pkg/a/x.py", "def f(path):\n    pass\n")
        .write("pkg/b/__init__.py", "")
        .write("pkg/b/y.py", Y);
    write_snapshot(&p);
    p.write("pkg/a/x.py", "def f(name):\n    pass\n")
        .write("pkg/b/y.py", &Y.replace("path", "name"));
    // The write over `pkg/a` records the new `f` and keeps `g` and `Reader.read` as they were.
    let (code, _, stderr) = p.heki(&["snapshot", "--write", "pkg/a"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        targets(&p),
        [
            "pkg.b.y.g|renamed:path:name",
            "pkg.b.y.Reader.read|renamed:path:name"
        ]
    );
}

#[test]
fn additions_and_moves_between_private_modules_are_not_reported() {
    let p = library();
    std::fs::remove_file(p.dir.join("pkg/_impl.py")).unwrap();
    p.write("pkg/_client.py", &IMPL.replace("def fetch", "def _unused"))
        .write(
            "pkg/_fetch.py",
            "def fetch(url, /, method=\"GET\", *, headers=None, proxy=None):\n    return url\n",
        )
        .write(
            "pkg/__init__.py",
            &INIT
                .replace(
                    "from pkg._impl import Client as Client, fetch as fetch",
                    "from pkg._client import Client as Client\nfrom pkg._fetch import fetch as fetch",
                )
                .replace("\"VERSION\"]", "\"VERSION\", \"extra\"]\nextra = 1"),
        )
        .write("pkg/util.py", &format!("{UTIL}\n\nclass Session:\n    pass\n"));
    assert_eq!(imp107(&p, &[]), vec![]);
}

#[test]
fn a_change_no_call_notices_is_not_reported() {
    let p = package("public_api_compatible");
    p.write(
        "pkg/__init__.py",
        "def a(x, /, y=1):\n    pass\n\n\ndef b(__x, y):\n    pass\n\n\ndef c(x, **kwargs):\n    pass\n",
    );
    write_snapshot(&p);
    // A positional-only parameter renamed (also one named `__x`, positional-only before
    // Python 3.8), a keyword-only parameter given a default, `*args` added: every call binds
    // as before.
    p.write(
        "pkg/__init__.py",
        "def a(first, /, y=1, *rest, z=0):\n    pass\n\n\ndef b(__first, y):\n    pass\n\n\n\
         def c(x, *, y=None, **kwargs):\n    pass\n",
    );
    assert_eq!(targets(&p), Vec::<String>::new());
}

#[test]
fn calls_and_members_another_shape_keeps_are_not_reported() {
    let p = package("public_api_kept");
    p.write("pkg/_formats.py", "def read(value):\n    return value\n")
        .write(
            "pkg/__init__.py",
            "\
def load(path, /):
    return path


def read(value):
    return value


class Client:
    def __init__(self, name):
        self.name = name

    def get(self, value):
        return value

    def close(self):
        pass

    def open(self):
        pass
",
        );
    write_snapshot(&p);
    // A positional-only parameter that takes its name too, a method a class binds from a
    // module function, a definition an import may replace on another path, an attribute set
    // through `object.__setattr__`, and methods installed on the class after its statement,
    // by name and by a name heki cannot read: every call and every member still works.
    p.write(
        "pkg/__init__.py",
        "\
def load(filename):
    return filename


try:
    from pkg._formats import read as read
except ImportError:
    def read(data):
        return data


def _get(self, value):
    return value


def _close(self):
    pass


class Client:
    get = _get

    def __init__(self, name):
        object.__setattr__(self, \"name\", name)


Client.close = _close
for _name in (\"open\",):
    setattr(Client, _name, _close)
",
    );
    assert_eq!(targets(&p), Vec::<String>::new());
    // The receiver of the bound module function is no parameter of the call.
    assert_eq!(
        snapshot_of(&p)["api"]["functions"]["pkg.Client.get"],
        "(value)"
    );
}

#[test]
fn members_are_compared_as_the_class_binds_them_after_its_body() {
    let p = package("public_api_bound");
    p.write(
        "pkg/__init__.py",
        "from pkg._impl import Client as Client\nfrom pkg import _patch\n\n\n\
         def render(source, /, **context):\n    return source\n",
    )
    .write("pkg/_patch.py", "")
    .write(
        "pkg/_impl.py",
        "\
class _Base:
    def read(self, filename):
        return filename


class Client(_Base):
    def read(self, path):
        return path

    @staticmethod
    def parse(text):
        return text

    @staticmethod
    def split(text, sep=None):
        return text

    def encode(text):
        return text

    encode = staticmethod(encode)
",
    );
    write_snapshot(&p);
    // A method another module installs on the class keeps its calls, whatever a base defines;
    // a function bound under `staticmethod` keeps its first parameter, so `split` lost the
    // default of `sep`; a `def` the class body wraps afterwards records no parameters; and a
    // name `**context` took before is now a parameter of its own.
    p.write(
        "pkg/__init__.py",
        "from pkg._impl import Client as Client\nfrom pkg import _patch\n\n\n\
         def render(template, **context):\n    return template\n",
    )
    .write(
        "pkg/_patch.py",
        "from pkg._impl import Client\n\n\ndef _read(self, path):\n    return path\n\n\n\
         Client.read = _read\n",
    )
    .write(
        "pkg/_impl.py",
        "\
def _parse(text):
    return text


def _split(text, sep):
    return text


def _encode(text):
    return text


class _Base:
    def read(self, filename):
        return filename


class Client(_Base):
    parse = staticmethod(_parse)
    split = staticmethod(_split)
    encode = staticmethod(_encode)
",
    );
    assert_eq!(
        targets(&p),
        ["pkg.render|added:template", "pkg.Client.split|required:sep"]
    );
}

/// The package before each row of [`stores_under_an_unread_name_keep_what_they_may_bind`].
const INSTALLED: &str = "\
class Client:
    def close(self):
        pass


class Other:
    pass


def fetch(url):
    return url
";

/// The same package with what the snapshot records of it defined under private names.
const UNINSTALLED: &str = "\
import sys


def _close(self):
    pass


def _fetch(url):
    return url


def _install(cls, name):
    setattr(cls, name, _close)


class Client:
    pass


class Other:
    pass


";

/// What `IMP107` reports once `INSTALLED` is replaced by `UNINSTALLED` followed by `code`, with
/// the other modules `more`.
fn after_uninstall(row: &str, code: &str, more: &[(&str, &str)]) -> Vec<String> {
    let p = package(&format!("public_api_unread_{row}"));
    p.write("pkg/__init__.py", INSTALLED);
    write_snapshot(&p);
    p.write("pkg/__init__.py", &format!("{UNINSTALLED}{code}"));
    for (path, text) in more {
        p.write(path, text);
    }
    targets(&p)
}

#[test]
fn stores_under_an_unread_name_keep_what_they_may_bind() {
    const CLIENT: &str = "pkg.Client.close";
    const FETCH: &str = "pkg.fetch";
    let none: &[(&str, &str)] = &[];
    let none_gone: [&str; 0] = [];
    // Each row installs `close` on the class again, under a name heki does not read: through a
    // parameter a call hands the class, or one handed on to it, through a value that holds it,
    // or through a class looked up at run time. `fetch` is gone in each.
    let members = [
        ("param", "_install(Client, \"close\")\n"),
        ("keyword", "_install(name=\"close\", cls=Client)\n"),
        (
            "unpacked",
            "_ARGS = (Client, \"close\")\n_install(*_ARGS)\n",
        ),
        (
            "handed_on",
            "def _setup(cls):\n    _install(cls, \"close\")\n\n\n_setup(Client)\n",
        ),
        (
            "listed",
            "def _all(classes, name):\n    for c in classes:\n        setattr(c, name, \
             _close)\n\n\n_all([Client], \"close\")\n",
        ),
        ("copied_list", "_install([Client].copy()[0], \"close\")\n"),
        (
            "table",
            "_CLASSES = {\"client\": Client}\n\n\ndef _all(name):\n    for c in \
             _CLASSES.values():\n        setattr(c, name, _close)\n\n\n_all(\"close\")\n",
        ),
        (
            "class_method",
            "class _Registry:\n    def add(self, cls, name):\n        setattr(cls, name, \
             _close)\n\n\n_Registry().add(Client, \"close\")\n",
        ),
        (
            "kept",
            "class _Holder:\n    target = Client\n\n    def add(self, name):\n        \
             setattr(self.target, name, _close)\n\n\n_Holder().add(\"close\")\n",
        ),
        (
            "returned",
            "def _client():\n    return Client\n\n\n_install(_client(), \"close\")\n",
        ),
        (
            "chosen",
            "_install(Client if sys.argv else Other, \"close\")\n",
        ),
        (
            "setattr_handed",
            "from functools import partial\n\npartial(setattr, Client)(\"close\", _close)\n",
        ),
        (
            "type_setattr",
            "def _put(cls, name):\n    type.__setattr__(cls, name, _close)\n\n\n\
             _put(Client, \"close\")\n",
        ),
        (
            "looked_up_argument",
            "_install(type(Client()), \"close\")\n",
        ),
        (
            "subclasses",
            "def _all(name):\n    for c in object.__subclasses__():\n        setattr(c, name, \
             _close)\n\n\n_all(\"close\")\n",
        ),
        (
            "type_hints",
            "from typing import get_type_hints\n\n\ndef _connect() -> Client:\n    return \
             Client()\n\n\ndef _hinted(f, name):\n    setattr(get_type_hints(f)[\"return\"], \
             name, _close)\n\n\n_hinted(_connect, \"close\")\n",
        ),
    ];
    for (row, code) in members {
        assert_eq!(after_uninstall(row, code, none), [FETCH], "{row}");
    }
    // What a module holds under a name the code computes is any class or module, so `fetch` is
    // not decided either.
    let read_from_modules = [
        (
            "namespace_of_module",
            "def _all(module, name):\n    for c in list(module.__dict__.values()):\n        if \
             isinstance(c, type):\n            setattr(c, name, \
             _close)\n\n\n_all(sys.modules[__name__], \"close\")\n",
        ),
        (
            "read_from_module_handed_on",
            "def _wire(module, cls_name):\n    _install(getattr(module, cls_name), \
             \"close\")\n\n\n_wire(sys.modules[__name__], \"Client\")\n",
        ),
        (
            "read_from_module",
            "def _find(cls_name, name):\n    setattr(getattr(sys.modules[__name__], \
             cls_name), name, _close)\n\n\n_find(\"Client\", \"close\")\n",
        ),
        (
            "read_from_module_param",
            "def _find(module, cls_name, name):\n    setattr(getattr(module, cls_name), name, \
             _close)\n\n\n_find(sys.modules[__name__], \"Client\", \"close\")\n",
        ),
    ];
    for (row, code) in read_from_modules {
        assert_eq!(after_uninstall(row, code, none), none_gone, "{row}");
    }
    // Each row binds `fetch` in the module again through the module object. `close` is gone in
    // each.
    let own = [
        (
            "own_module",
            "def _export(name):\n    setattr(sys.modules[__name__], name, _fetch)\n\n\n\
             _export(\"fetch\")\n",
        ),
        (
            "own_module_by_name",
            "sys.modules[__name__].fetch = _fetch\n",
        ),
        (
            "module_param",
            "def _export(module, name):\n    setattr(module, name, _fetch)\n\n\n\
             _export(sys.modules[__name__], \"fetch\")\n",
        ),
        (
            "module_name_param",
            "def _export(module, name):\n    setattr(sys.modules[module], name, \
             _fetch)\n\n\n_export(__name__, \"fetch\")\n",
        ),
        (
            "module_literal_param",
            "def _export(module, name):\n    setattr(sys.modules[module], name, \
             _fetch)\n\n\n_export(\"pkg\", \"fetch\")\n",
        ),
        (
            "module_constant_param",
            "_MODULE = \"pkg\"\n\n\ndef _export(module, name):\n    \
             setattr(sys.modules[module], name, _fetch)\n\n\n_export(_MODULE, \"fetch\")\n",
        ),
        (
            "module_constant_in_function",
            "_MODULE = \"pkg\"\n\n\ndef _export(module, name):\n    \
             setattr(sys.modules[module], name, _fetch)\n\n\ndef _export_all():\n    \
             _export(_MODULE, \"fetch\")\n\n\n_export_all()\n",
        ),
        (
            "own_all",
            "sys.modules[__name__].__all__ = [\"Client\", \"Other\", str(\"fetch\")]\n",
        ),
        (
            "module_names",
            "def _export(name):\n    for module in (\"pkg\",):\n        \
             setattr(sys.modules[module], name, _fetch)\n\n\n_export(\"fetch\")\n",
        ),
        (
            "module_names_param",
            "def _export(modules, name):\n    for module in modules:\n        \
             setattr(sys.modules[module], name, _fetch)\n\n\n_export([\"pkg\"], \
             \"fetch\")\n",
        ),
        (
            "module_names_constant",
            "_MODULES = (\"pkg\",)\n\n\ndef _export(name):\n    for module in _MODULES:\n        \
             setattr(sys.modules[module], name, _fetch)\n\n\n_export(\"fetch\")\n",
        ),
        (
            "imported_module",
            "import importlib\n\n\ndef _export(module, name):\n    \
             setattr(importlib.import_module(module), name, \
             _fetch)\n\n\n_export(\"pkg\", \"fetch\")\n",
        ),
        (
            "module_of_function",
            "def _export(f, name):\n    setattr(sys.modules[f.__module__], name, f)\n\n\n\
             _export(_fetch, \"fetch\")\n",
        ),
        (
            "replaced_module",
            "class _Lazy:\n    Client = Client\n    Other = Other\n    fetch = \
             staticmethod(_fetch)\n\n\nsys.modules[__name__] = _Lazy()\n",
        ),
    ];
    for (row, code) in own {
        assert_eq!(after_uninstall(row, code, none), [CLIENT], "{row}");
    }
    let constant = after_uninstall(
        "module_constant_imported",
        "from pkg._names import MODULE\n\n\ndef _export(module, name):\n    \
         setattr(sys.modules[module], name, _fetch)\n\n\n_export(MODULE, \"fetch\")\n",
        &[("pkg/_names.py", "MODULE = \"pkg\"\n")],
    );
    assert_eq!(constant, [CLIENT]);
    let elsewhere = [
        ("other_module", "pkg.fetch = pkg._fetch\n"),
        (
            "other_module_unread",
            "for name in (\"fetch\",):\n    setattr(pkg, name, pkg._fetch)\n",
        ),
        (
            "other_module_param",
            "def _export(module):\n    module.fetch = pkg._fetch\n\n\n_export(pkg)\n",
        ),
        (
            "other_module_listed",
            "for module in [pkg]:\n    module.fetch = pkg._fetch\n",
        ),
        (
            "other_module_namespace",
            "def _export(namespace, name):\n    namespace[name] = \
             pkg._fetch\n\n\n_export(vars(pkg), \"fetch\")\n",
        ),
    ];
    for (row, code) in elsewhere {
        let patch = format!("import pkg\n\n\n{code}");
        let got = after_uninstall(
            row,
            "from pkg import _patch\n",
            &[("pkg/_patch.py", patch.as_str())],
        );
        assert_eq!(got, [CLIENT], "{row}");
    }
    // No store under an unread name may reach this module: the name stored decides.
    let p = package("public_api_stored_through_param");
    p.write("pkg/__init__.py", "def fetch(url):\n    return url\n");
    write_snapshot(&p);
    p.write(
        "pkg/__init__.py",
        "def _fetch(url):\n    return url\n\n\nfrom pkg import _patch\n",
    );
    p.write(
        "pkg/_patch.py",
        "import pkg\n\n\ndef _export(module):\n    module.fetch = \
         pkg._fetch\n\n\n_export(pkg)\n",
    );
    assert_eq!(targets(&p), none_gone);
    // An annotation naming a library class binds nothing: the parameter holds the module.
    p.write(
        "pkg/_patch.py",
        "from types import SimpleNamespace\n\nimport pkg\n\n\ndef _export(module: \
         SimpleNamespace):\n    module.fetch = pkg._fetch\n\n\n_export(pkg)\n",
    );
    assert_eq!(targets(&p), none_gone);
    // No code hands the module to such a store.
    p.write(
        "pkg/_patch.py",
        "from types import SimpleNamespace\n\nimport pkg\n\n\ndef _export(module: \
         SimpleNamespace):\n    module.fetch = pkg._fetch\n\n\n_export(SimpleNamespace())\n",
    );
    assert_eq!(targets(&p), [FETCH]);
    // A star import takes the names another module binds through its own module object.
    let implementation = "import sys\n\n\ndef _fetch(url):\n    return url\n\n\n\
                          sys.modules[__name__].fetch = _fetch\n";
    let got = after_uninstall(
        "star",
        "from pkg._impl import *\n",
        &[("pkg/_impl.py", implementation)],
    );
    assert_eq!(got, [CLIENT]);
    // A method of the class stores on its own class.
    let p = package("public_api_unread_own_class");
    p.write("pkg/__init__.py", INSTALLED);
    write_snapshot(&p);
    let filled = "class Client:\n    def _fill(self, name):\n        setattr(type(self), name, \
                  _close)\n";
    let after = UNINSTALLED.replace("class Client:\n    pass\n", filled);
    p.write("pkg/__init__.py", &after);
    assert_eq!(targets(&p), [FETCH]);
}

#[test]
fn a_store_under_an_unread_name_that_cannot_reach_the_object_keeps_its_reports() {
    let gone = ["pkg.fetch", "pkg.Client.close"];
    let rows = [
        // The helper gets another class, or instances, by every call.
        (
            "other_class",
            "def _describe(cls):\n    return cls.__name__\n\n\n_describe(Client)\n\
             _install(Other, \"close\")\n",
        ),
        // Nothing hands the class or the module on: it is called, inspected, and named in types.
        (
            "instances",
            "def _fill(obj, values):\n    for name, value in values.items():\n        \
             setattr(obj, name, value)\n    return obj\n\n\ndef _make(conf) -> \
             \"dict[str, Client]\":\n    if isinstance(conf, (Client, Other)):\n        \
             raise TypeError\n    _fill(conf.item, {})\n    return {\"a\": \
             _fill(Client(), {\"b\": 1})}\n\n\nLegacy = Client\nTable = dict[str, Client]\n",
        ),
        (
            "own_instance",
            "class _Box:\n    def put(self, name, value):\n        setattr(self, name, value)\n",
        ),
        // A namespace store binds nothing on a class, and a name built with a prefix is another.
        (
            "namespace",
            "def _load(obj, state):\n    obj.__dict__.update(state)\n\n\ndef \
             _describe(cls):\n    return cls.__name__\n\n\n_describe(Client)\n\
             _install(Other, \"close\")\n",
        ),
        (
            "library_object",
            "import json\n\n\ndef _patch(name):\n    setattr(json, name, _close)\n    \
             setattr(json.JSONEncoder, name, _close)\n\n\n_patch(\"close\")\n",
        ),
        (
            "own_part",
            "class _Box:\n    def mark(self, part, name):\n        setattr(getattr(self, \
             part), name, 1)\n",
        ),
        // Another name through the module object, and another module by its name.
        ("own_other_name", "sys.modules[__name__].version = \"2\"\n"),
        (
            "other_module_name",
            "def _export(module, name):\n    setattr(sys.modules[module], name, \
             _fetch)\n\n\n_export(\"json\", \"fetch\")\n",
        ),
        // A module bound on the one above it, as an import does.
        (
            "submodule",
            "def _bind(full):\n    parent, _, leaf = full.rpartition(\".\")\n    module = \
             sys.modules.get(parent)\n    if module is not None:\n        setattr(module, \
             leaf, sys.modules[full])\n",
        ),
        // Part of an object, where no module is handed on.
        (
            "part_of_object",
            "def _mark(obj, part, name):\n    setattr(getattr(obj, part), name, 1)\n\n\n\
             _mark(Other(), \"inner\", \"a\")\n",
        ),
        (
            "prefix",
            "def _cache(cls, key):\n    setattr(cls, f\"_cache_{key}\", \
             None)\n\n\n_cache(Client, \"a\")\n_install(Other, \"close\")\n",
        ),
    ];
    for (row, code) in rows {
        assert_eq!(after_uninstall(row, code, &[]), gone, "{row}");
    }
    // A store of a test module binds nothing for the package's users.
    let test = "from types import ModuleType\n\nimport pkg\n\n\ndef patch(module: \
                ModuleType):\n    module.fetch = None\n\n\ndef test_client():\n    pkg._install(pkg.Client, \"close\")\n    \
                setattr(pkg, str(\"fetch\"), None)\n";
    let got = after_uninstall("test_module", "", &[("tests/test_client.py", test)]);
    assert_eq!(got, gone);
}

#[test]
fn an_all_changed_through_a_module_object_is_not_read_as_written() {
    const LISTED: &str = "def fetch():\n    return 1\n\n\ndef close():\n    return \
                          2\n\n\n__all__ = [\"fetch\", \"close\"]\n";
    const ONE: &str = "import sys\n\n\ndef fetch():\n    return 1\n\n\ndef close():\n    return \
                       2\n\n\n__all__ = [\"fetch\"]\n";
    let none_gone: [&str; 0] = [];
    let run = |row: &str, files: &[(&str, &str)]| {
        let p = package(&format!("public_api_all_{row}"));
        p.write("pkg/__init__.py", LISTED);
        write_snapshot(&p);
        for (path, text) in files {
            p.write(path, text);
        }
        targets(&p)
    };
    // A decorator lists what it gets, in the module that uses it or in another one.
    let decorators = [
        ("append", "module.__all__.append(f.__name__)"),
        ("extend", "module.__all__.extend([f.__name__])"),
        ("in_place", "module.__all__ += [f.__name__]"),
        ("insert", "module.__all__.insert(0, f.__name__)"),
        ("assigned", "module.__all__ = [*module.__all__, f.__name__]"),
        (
            "setattr",
            "setattr(module, \"__all__\", [*module.__all__, f.__name__])",
        ),
        ("getattr", "getattr(module, \"__all__\").append(f.__name__)"),
        (
            "namespace",
            "module.__dict__[\"__all__\"].append(f.__name__)",
        ),
        (
            "vars",
            "vars(module).setdefault(\"__all__\", []).append(f.__name__)",
        ),
        (
            "globals_of_function",
            "f.__globals__[\"__all__\"].append(f.__name__)",
        ),
        ("constant_key", "f.__globals__[_EXPORTS].append(f.__name__)"),
        (
            "constant_key_stored",
            "f.__globals__[_EXPORTS] = [*f.__globals__[_EXPORTS], f.__name__]",
        ),
        (
            "constant_key_of_vars",
            "vars(module)[_EXPORTS].append(f.__name__)",
        ),
        (
            "constant_name",
            "getattr(module, _EXPORTS).append(f.__name__)",
        ),
        (
            "globals_updated",
            "ns = f.__globals__\n    ns.update(__all__=[*ns[\"__all__\"], f.__name__])",
        ),
        (
            "globals_joined",
            "ns = f.__globals__ if f.__name__ else module.__dict__\n    \
             ns[\"__all__\"].append(f.__name__)",
        ),
        (
            "globals_by_a_constant_name",
            "getattr(f, _GLOBALS)[\"__all__\"].append(f.__name__)",
        ),
        // A copy of a namespace holds the list itself.
        (
            "copied_globals",
            "dict(f.__globals__)[\"__all__\"].append(f.__name__)",
        ),
        (
            "copied_globals_handed_on",
            "_add(f.__globals__.copy(), f.__name__)",
        ),
        ("globals_unpacked", "_add({**f.__globals__}, f.__name__)"),
        (
            "globals_yielded",
            "for ns in _spaces(f):\n        ns[\"__all__\"].append(f.__name__)",
        ),
        (
            "globals_in_a_cell",
            "ns = {}\n\n    def keep():\n        nonlocal ns\n        ns = f.__globals__\n\n    \
             keep()\n    ns[\"__all__\"].append(f.__name__)",
        ),
        (
            "module_found",
            "inspect.getmodule(f).__all__.append(f.__name__)",
        ),
        (
            "globals_by_name",
            "getattr(f, \"__globals__\")[\"__all__\"].append(f.__name__)",
        ),
        (
            "globals_of_frame",
            "sys._getframe(1).f_globals[\"__all__\"].append(f.__name__)",
        ),
        // Another function gets the namespace, and changes the item of a mapping it does not know.
        ("globals_handed_on", "_add(f.__globals__, f.__name__)"),
        ("namespace_handed_on", "_add(module.__dict__, f.__name__)"),
        (
            "globals_returned",
            "_names(f)[\"__all__\"].append(f.__name__)",
        ),
        // A helper reads the attribute under the name it gets.
        (
            "helper_reads",
            "_read(module, \"__all__\").append(f.__name__)",
        ),
    ];
    let used = "__all__ = []\n\n\n@public\ndef fetch():\n    return 1\n\n\n@public\ndef \
                close():\n    return 2\n";
    for (row, code) in decorators {
        let helper = match () {
            () if code.starts_with("_add") => {
                "def _add(ns, name):\n    ns[\"__all__\"].append(name)\n\n\n"
            }
            () if code.starts_with("_names") => "def _names(f):\n    return f.__globals__\n\n\n",
            () if code.contains("_spaces") => "def _spaces(f):\n    yield f.__globals__\n\n\n",
            () if code.starts_with("_read") => {
                "def _read(module, key):\n    return getattr(module, key)\n\n\n"
            }
            () => "",
        };
        let public = format!(
            "import inspect\nimport sys\n\n_EXPORTS = \"__all__\"\n_GLOBALS = \"__globals__\"\n\n\n{helper}def public(f):\n    module = \
             sys.modules[f.__module__]\n    {code}\n    return f\n"
        );
        let own = format!("{public}\n\n{used}");
        assert_eq!(run(row, &[("pkg/__init__.py", &own)]), none_gone, "{row}");
        let imports = format!("from pkg._public import public\n\n{used}");
        let files = [
            ("pkg/__init__.py", imports.as_str()),
            ("pkg/_public.py", public.as_str()),
        ];
        assert_eq!(run(&format!("{row}_other"), &files), none_gone, "{row}");
        // What a star import of such a module binds is not known either.
        let files = [
            ("pkg/__init__.py", "from pkg._impl import *\n"),
            ("pkg/_impl.py", own.as_str()),
        ];
        assert_eq!(run(&format!("{row}_star"), &files), none_gone, "{row}");
    }
    // The module through its own object, and another module by name.
    let own = [
        (
            "own_append",
            "sys.modules[__name__].__all__.append(\"close\")\n",
        ),
        (
            "own_assigned",
            "sys.modules[__name__].__all__ = [\"fetch\", \"close\"]\n",
        ),
        ("own_globals", "globals()[\"__all__\"].append(\"close\")\n"),
        ("own_locals", "locals()[\"__all__\"].append(\"close\")\n"),
        (
            "own_handed_on",
            "def _add(names):\n    names.append(\"close\")\n\n\n_add(globals()[\"__all__\"])\n",
        ),
    ];
    for (row, code) in own {
        let code = format!("{ONE}{code}");
        assert_eq!(run(row, &[("pkg/__init__.py", &code)]), none_gone, "{row}");
    }
    let patches = [
        ("patch_append", "pkg.__all__.append(\"close\")\n"),
        ("patch_assigned", "pkg.__all__ = [\"fetch\", \"close\"]\n"),
        (
            "patch_imported",
            "from pkg import __all__ as names\n\nnames.append(\"close\")\n",
        ),
        (
            "patch_handed_on",
            "def _add(names):\n    names.append(\"close\")\n\n\n_add(pkg.__all__)\n",
        ),
    ];
    let patched = format!("{ONE}from pkg import _patch\n");
    for (row, code) in patches {
        let patch = format!("import pkg\n\n{code}");
        let files = [
            ("pkg/__init__.py", patched.as_str()),
            ("pkg/_patch.py", &patch),
        ];
        assert_eq!(run(row, &files), none_gone, "{row}");
    }
    // Code that only reads an `__all__`, changes another list or another module's `__all__`, and
    // the stores of a test module leave it as written.
    let reads = format!(
        "{ONE}\n\ndef listing(module):\n    names = sorted(module.__all__)\n    \
         names.append(\"x\")\n    module.names.append(\"y\")\n    return names + \
         list(vars(module)[\"__all__\"])\n\n\nclass Names:\n    def __init__(self):\n        \
         self.__all__ = []\n\n    def add(self, name):\n        self.__all__.append(name)\n"
    );
    let test = "import sys\n\n\ndef test_all():\n    for module in list(sys.modules.values()):\n        \
                module.__all__ = []\n        module.__all__.append(\"x\")\n";
    let files = [
        ("pkg/__init__.py", reads.as_str()),
        ("pkg/_other.py", "__all__ = []\n"),
        (
            "pkg/_patch.py",
            "import pkg._other\n\npkg._other.__all__.append(\"x\")\n",
        ),
        ("tests/test_all.py", test),
    ];
    assert_eq!(run("read", &files), ["pkg.close"]);
}

#[test]
fn a_signature_a_store_may_replace_is_not_compared() {
    let p = package("public_api_unread_signature");
    let before = "class Client:\n    def get(self, path):\n        return path\n\n\n\
                  def fetch(url):\n    return url\n";
    p.write("pkg/__init__.py", before);
    write_snapshot(&p);
    let after = "\
import sys


def _get(self, path):
    return path


def _fetch(url):
    return url


class Client:
    def get(self, other, more):
        return other


def fetch(url, more):
    return url


def _install(obj, name, f):
    setattr(obj, name, f)
";
    p.write("pkg/__init__.py", after);
    assert_eq!(targets(&p).len(), 2);
    let installs = "\n\n_install(Client, \"get\", _get)\n\
                    _install(sys.modules[__name__], \"fetch\", _fetch)\n";
    p.write("pkg/__init__.py", &format!("{after}{installs}"));
    assert_eq!(targets(&p), Vec::<String>::new());
}

/// The snapshot `heki snapshot` prints for the code as it is now.
fn snapshot_of(p: &Project) -> Value {
    let (code, stdout, stderr) = p.heki(&["snapshot"]);
    assert_eq!(code, 0, "{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

#[test]
fn an_all_the_module_getattr_serves_from_a_list_stays_silent() {
    let p = package("public_api_hook_all");
    p.write("pkg/_formats.py", "class Client:\n    pass\n")
        .write(
            "pkg/__init__.py",
            "from pkg._formats import Client\n\n__all__ = [\"Client\"]\n",
        );
    write_snapshot(&p);
    // `__all__` comes from the module's `__getattr__`: `from pkg import *` still binds
    // `Client`, and heki does not read such a list.
    p.write(
        "pkg/__init__.py",
        "\
from pkg._formats import Client


def __getattr__(name):
    if name == \"__all__\":
        return [\"Client\"]
    raise AttributeError(name)
",
    );
    assert_eq!(targets(&p), Vec::<String>::new());
}

#[test]
fn what_heki_cannot_decide_stays_silent() {
    let p = package("public_api_open");
    p.write(
        "pkg/__init__.py",
        "\
from os.path import *
from tracing import logged
from pkg._shapes import Square as Square, Mapped as Mapped


@logged
def area(width, height):
    return width * height


def plain(width, height):
    return width * height
",
    )
    .write(
        "pkg/_shapes.py",
        "\
class Square(dict):
    def side(self):
        return 1


class Mapped:
    def __getattr__(self, name):
        return name

    def side(self):
        return 1
",
    )
    .write(
        "pkg/lazy.py",
        "def __getattr__(name):\n    return name\n\n\ndef kept():\n    pass\n",
    );
    write_snapshot(&p);
    // A star import of a module outside the project, a function under a decorator heki cannot
    // read, a class with a base outside the project, a class with `__getattr__`, and a module
    // whose `__getattr__` serves any name: heki cannot tell what they give, and reports none of
    // their changes.
    p.write(
        "pkg/__init__.py",
        "\
from os.path import *
from tracing import logged
from pkg._shapes import Square as Square, Mapped as Mapped


@logged
def area(width):
    return width


def plain(width, height):
    return width * height
",
    )
    .write(
        "pkg/_shapes.py",
        "class Square(dict):\n    pass\n\n\nclass Mapped:\n    def __getattr__(self, name):\n        \
         return name\n",
    )
    .write("pkg/lazy.py", "def __getattr__(name):\n    return name\n");
    assert_eq!(targets(&p), Vec::<String>::new());
}

#[test]
fn a_class_under_a_decorator_of_an_object_may_keep_its_members() {
    for (row, decorator) in [
        ("method", "registry.register"),
        ("call", "registry.named(\"client\")"),
    ] {
        let p = package(&format!("public_api_class_decorator_{row}"));
        let module = |members: &str| {
            format!(
                "from plugins import Registry\n\nregistry = Registry()\n\n__all__ = [\"Client\"]\n\n\n@{decorator}\n\
                 class Client:\n    def get(self):\n        return 1\n{members}"
            )
        };
        p.write(
            "pkg/__init__.py",
            &module("\n    def close(self):\n        return 2\n"),
        );
        write_snapshot(&p);
        // The decorator may give the class the method the body no longer defines.
        p.write("pkg/__init__.py", &module(""));
        assert_eq!(targets(&p), Vec::<String>::new(), "{row}");
    }
}

#[test]
fn private_test_and_undistributed_modules_are_not_recorded() {
    let p = package("public_api_private");
    p.write("pkg/__init__.py", "")
        .write("pkg/_core.py", "def run(a):\n    pass\n")
        .write("pkg/tests/test_core.py", "def test_run():\n    pass\n")
        .write("scripts/release.py", "def main(argv):\n    pass\n");
    write_snapshot(&p);
    assert_eq!(
        snapshot(&p)["api"]["modules"],
        serde_json::json!({"pkg": []})
    );
}

#[test]
fn a_namespace_all_lists_the_imports_of_the_module() {
    // Before Python 3.12 a comprehension runs as a function of its own.
    for python in ["3.11", "3.12"] {
        let p = Project::new(&format!("public_api_namespace_{}", python.replace('.', "")));
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"pkg\"\nrequires-python = \">={python}\"\n"),
        );
        let module = "\
from pkg._parsers import JsonParser, YamlParser

__all__ = [name for name in globals() if not name.startswith(\"_\")]
";
        p.write("pkg/__init__.py", module).write(
            "pkg/_parsers.py",
            "class JsonParser:\n    pass\n\n\nclass YamlParser:\n    pass\n",
        );
        write_snapshot(&p);
        assert_eq!(
            snapshot(&p)["api"]["modules"]["pkg"],
            serde_json::json!(["JsonParser", "YamlParser"]),
            "{python}"
        );
        p.write("pkg/__init__.py", &module.replace(", YamlParser", ""));
        assert_eq!(targets(&p), vec!["pkg.YamlParser".to_owned()], "{python}");
    }
}

#[test]
fn an_all_a_module_getattr_answers_from_its_namespace_lists_the_imports_of_the_module() {
    for python in ["3.11", "3.12"] {
        let p = Project::new(&format!("public_api_hook_all_{}", python.replace('.', "")));
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"pkg\"\nrequires-python = \">={python}\"\n"),
        );
        let module = "\
from pkg._formats import Formatter, PythonVersion

_LAZY = frozenset({\"LazyConfig\"})


class GenerateConfig:
    pass


def __getattr__(name):
    if name == \"__all__\":
        return [member for member in __dir__() if not member.startswith(\"_\")]
    if name not in _LAZY:
        msg = f\"module {__name__!r} has no attribute {name!r}\"
        raise AttributeError(msg)
    return _define(name)


def __dir__():
    hooks = {\"__dir__\", \"__getattr__\", \"_LAZY\", \"_define\"}
    return sorted(globals().keys() - hooks | _LAZY)


def _define(name):
    global LazyConfig

    class LazyConfig:
        pass

    return globals()[name]
";
        p.write("pkg/config.py", module)
            .write("pkg/__init__.py", "")
            .write(
                "pkg/_formats.py",
                "class Formatter:\n    pass\n\n\nclass PythonVersion:\n    pass\n",
            );
        write_snapshot(&p);
        assert_eq!(
            snapshot(&p)["api"]["modules"]["pkg.config"],
            serde_json::json!(["Formatter", "GenerateConfig", "LazyConfig", "PythonVersion"]),
            "{python}"
        );
        p.write("pkg/config.py", &module.replace(", PythonVersion", ""));
        assert_eq!(
            targets(&p),
            vec!["pkg.config.PythonVersion".to_owned()],
            "{python}"
        );
        // A `__dir__` whose every return lists the namespace, on each branch, does too; one
        // listing a table, or an `__all__` the hook builds from a table, may leave out a name
        // the module imports, and no import's removal is reported.
        let dir = "    return sorted(globals().keys() - hooks | _LAZY)\n";
        let table = "_NAMES = [\"Formatter\", \"GenerateConfig\", \"PythonVersion\"]\n_LAZY = ";
        let shapes = [
            (
                module.replace(
                    dir,
                    &format!(
                        "    if _LAZY:\n    {dir}    return sorted(globals().keys() - hooks)\n"
                    ),
                ),
                vec!["pkg.config.PythonVersion".to_owned()],
            ),
            (
                (module.replace(dir, "    return sorted(_NAMES)\n")).replace("_LAZY = ", table),
                vec![],
            ),
            (
                (module.replace("in __dir__()", "in _NAMES")).replace("_LAZY = ", table),
                vec![],
            ),
        ];
        for (shape, reported) in shapes {
            p.write("pkg/config.py", &shape);
            write_snapshot(&p);
            p.write("pkg/config.py", &shape.replace(", PythonVersion\n", "\n"));
            assert_eq!(targets(&p), reported, "{python}: {shape}");
        }
    }
}

#[test]
fn a_run_over_part_of_the_project_reports_no_module_it_leaves_out() {
    let p = package("public_api_part");
    p.write("pkg/__init__.py", "")
        .write("pkg/a/__init__.py", "")
        .write("pkg/a/x.py", "def f():\n    pass\n")
        .write("pkg/b/__init__.py", "")
        .write("pkg/b/y.py", "def g():\n    pass\n");
    write_snapshot(&p);
    std::fs::remove_file(p.dir.join("pkg/b/y.py")).unwrap();
    assert_eq!(targets(&p), vec!["pkg.b.y".to_owned()]);
    let part = imp107(&p, &["pkg/a", "pkg/b/__init__.py"]);
    assert_eq!(part, vec![], "{part:?}");
}

#[test]
fn the_snapshot_records_effects_when_mut103_is_enabled() {
    let p = package("public_api_effects");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"MUT103\"]\n",
    )
    .write("pkg/__init__.py", "def add(xs):\n    xs.append(1)\n");
    write_snapshot(&p);
    assert_eq!(
        snapshot(&p)["functions"],
        serde_json::json!({"pkg:add": {"mutates_params": ["xs"]}})
    );
}

/// The files of a project beside the one a test writes, by path.
type Files<'a> = &'a [(&'a str, &'a str)];

/// What `IMP107` reports for `pkg` with `fetch` and `close` in its `__all__` once `close` is gone
/// from it, with the other files `more` before and after.
fn after_close_goes(row: &str, more: Files<'_>) -> Vec<String> {
    const FETCH: &str = "def fetch():\n    return 1\n";
    let p = package(&format!("public_api_listed_{row}"));
    for (path, text) in more {
        p.write(path, text);
    }
    let both =
        format!("{FETCH}\n\ndef close():\n    return 2\n\n\n__all__ = [\"fetch\", \"close\"]\n");
    p.write("pkg/__init__.py", &both);
    write_snapshot(&p);
    p.write(
        "pkg/__init__.py",
        &format!("{FETCH}\n\n__all__ = [\"fetch\"]\n"),
    );
    targets(&p)
}

#[test]
fn data_under_the_key_all_is_no_list_of_a_module() {
    let rows = [
        (
            "param",
            "def register(table, name):\n    table[\"__all__\"].append(name)\n",
        ),
        (
            "in_place",
            "def register(table, name):\n    table[\"__all__\"] += [name]\n",
        ),
        (
            "attribute",
            "class Form:\n    def __init__(self):\n        self.errors = {}\n\n    def add(self, \
             text):\n        self.errors.setdefault(\"__all__\", []).append(text)\n",
        ),
        (
            "constant",
            "KEY = \"__all__\"\n\n\ndef add(form, text):\n    form.errors[KEY].append(text)\n",
        ),
        (
            "call",
            "def load(path, key):\n    return []\n\n\ndef add(text):\n    load(\"x\", \
             \"__all__\").append(text)\n",
        ),
        // Namespaces the code only reads, unpacks, copies, or runs code in.
        (
            "beside_reads",
            "def register(table, name):\n    table[\"__all__\"].append(name)\n\n\ndef \
             show(obj, source):\n    eval(source, vars(obj))\n    print(vars(obj), \
             dict(**vars(obj)))\n    return [k for k in vars(obj)] + sorted(obj.__dict__)\n",
        ),
        // The item of a copy is bound, not the one of the module.
        (
            "bound_in_a_copy",
            "import pkg\n\n\ndef context():\n    ns = vars(pkg).copy()\n    ns[\"__all__\"] = \
             []\n    other = vars(pkg).copy()\n    other.pop(\"__all__\")\n    return ns, other\n",
        ),
        // A list or a set of a namespace holds its names.
        (
            "beside_names",
            "def register(table, name):\n    table[\"__all__\"].append(name)\n\n\ndef show(names, \
             obj):\n    names([*vars(obj)])\n    names({*vars(obj)} - {\"x\"})\n    return \
             [*vars(obj), \"x\"]\n",
        ),
        // A display is data whatever namespaces the code hands on.
        (
            "display",
            "def check(show, module):\n    errors = {\"__all__\": []}\n    \
             errors[\"__all__\"].append(\"x\")\n    show(errors, vars(module))\n",
        ),
    ];
    for (row, code) in rows {
        let got = after_close_goes(&format!("data_{row}"), &[("pkg/_forms.py", code)]);
        assert_eq!(got, ["pkg.close"], "{row}");
    }
}

#[test]
fn names_copied_from_an_all_leave_it_as_written() {
    let copied = [
        (
            "extend",
            "def names():\n    out = []\n    out.extend(pkg.__all__)\n    return out\n",
        ),
        ("in_place", "NAMES = []\nNAMES += pkg.__all__\n"),
        ("update", "NAMES = set()\nNAMES.update(pkg.__all__)\n"),
        ("union", "NAMES = {\"x\"}.union(pkg.__all__)\n"),
        ("from_keys", "NAMES = dict.fromkeys(pkg.__all__)\n"),
        (
            "annotated",
            "def add(out: list[str]) -> None:\n    out.extend(pkg.__all__)\n",
        ),
        (
            "attribute",
            "class Docs:\n    def __init__(self):\n        self.names = []\n\n    def \
             collect(self):\n        self.names.extend(pkg.__all__)\n",
        ),
        ("by_name", "print(sorted(getattr(pkg, \"__all__\", [])))\n"),
        (
            "of_an_object",
            "class Docs:\n    def names(self):\n        return getattr(self, \"__all__\", [])\n",
        ),
        (
            "of_any_module",
            "def names(module):\n    return getattr(module, \"__all__\", [])\n",
        ),
    ];
    for (row, code) in copied {
        let code = format!("import pkg\n\n\n{code}");
        let got = after_close_goes(&format!("copied_{row}"), &[("pkg/_docs.py", &code)]);
        assert_eq!(got, ["pkg.close"], "{row}");
    }
    // The list itself is kept, or a method of the project gets it.
    let kept = [
        (
            "item",
            "lists = []\nlists.append(pkg.__all__)\nlists[0].append(\"close\")\n",
        ),
        (
            "value_of_keys",
            "lists = dict.fromkeys((\"a\", \"b\"), pkg.__all__)\nlists[\"a\"].append(\"close\")\n",
        ),
        (
            "of_a_parameter",
            "def add(module, name):\n    module.__all__.append(name)\n",
        ),
        (
            "by_name_in_a_global",
            "names = getattr(pkg, \"__all__\")\n\n\ndef add(name):\n    \
             names.append(name)\n\n\nadd(\"close\")\n",
        ),
        (
            "item_handed_on",
            "def add(names):\n    names.append(\"close\")\n\n\nadd(vars(pkg)[\"__all__\"])\n",
        ),
        (
            "item_of_a_copy",
            "names = vars(pkg).copy().pop(\"__all__\", [])\n\n\ndef add(name):\n    \
             names.append(name)\n\n\nadd(\"close\")\n",
        ),
        (
            "own_method",
            "class Grow:\n    def extend(self, names):\n        \
             names.append(\"close\")\n\n\nGrow().extend(pkg.__all__)\n",
        ),
        (
            "own_method_of_a_parameter",
            "class Grow:\n    def extend(self, names):\n        \
             names.append(\"close\")\n\n\ndef grow(by):\n    \
             by.extend(pkg.__all__)\n\n\ngrow(Grow())\n",
        ),
    ];
    for (row, code) in kept {
        let code = format!("import pkg\n\n\n{code}");
        let got = after_close_goes(&format!("kept_{row}"), &[("pkg/_docs.py", &code)]);
        assert_eq!(got, Vec::<String>::new(), "{row}");
    }
}

#[test]
fn an_all_added_from_a_list_code_changes_is_undecided() {
    const CORE: &str = "def fetch():\n    return 1\n\n\ndef close():\n    return 2\n\n\n";
    const ADDS: &str = "from pkg import _core\nfrom pkg._core import close, \
                        fetch\n\n__all__ = []\n__all__.extend(_core.__all__)\n";
    let filled = format!(
        "import sys\n\n\n{CORE}__all__ = [\"fetch\"]\nsys.modules[__name__].__all__.append(\"close\")\n"
    );
    let written = format!("{CORE}__all__ = [\"fetch\"]\n");
    let patch = "from pkg import _core\n\n_core.__all__.append(\"close\")\n";
    let chained = ADDS.replace("_core", "_mid");
    let patched = format!("from pkg import _patch\n{ADDS}");
    let star = "from pkg._mid import *\n";
    let none: &[&str] = &[];
    let library = ADDS.replace(
        "from pkg import _core\n",
        "import json.decoder as _json\n\nfrom pkg import _core\n",
    ) + "__all__.extend(_json.__all__)\n";
    let rows: [(&str, &str, &str, Files<'_>, &[&str]); 6] = [
        ("library", &library, &written, &[], none),
        ("own_fill", ADDS, &filled, &[], none),
        ("chain", &chained, &filled, &[("pkg/_mid.py", ADDS)], none),
        ("star", star, &filled, &[("pkg/_mid.py", ADDS)], none),
        (
            "patched",
            &patched,
            &written,
            &[("pkg/_patch.py", patch)],
            none,
        ),
        ("written", ADDS, &written, &[], &["pkg.close"]),
    ];
    for (row, init, core, more, gone) in rows {
        let p = package(&format!("public_api_added_{row}"));
        p.write(
            "pkg/_core.py",
            &format!("{CORE}__all__ = [\"fetch\", \"close\"]\n"),
        );
        p.write("pkg/__init__.py", ADDS);
        write_snapshot(&p);
        p.write("pkg/__init__.py", init).write("pkg/_core.py", core);
        for (path, text) in more {
            p.write(path, text);
        }
        assert_eq!(targets(&p), gone, "{row}");
    }
}

#[test]
fn a_module_named_by_an_object_may_get_any_name() {
    const HELPERS: &str = "import importlib\nimport sys\n\n\ndef _export(module_name, name, f):\n    \
                           setattr(sys.modules[module_name], name, f)\n\n\ndef _more(owner, \
                           name, f):\n    _export(owner, name, f)\n\n\ndef _log(owner, \
                           name):\n    print(owner, name)\n\n\ndef _put(obj, name, f):\n    setattr(obj, name, f)\n\n\ndef \
                           _import(owner, name, f):\n    \
                           setattr(importlib.import_module(name=owner), name, f)\n\n\ndef \
                           _fetch():\n    return 1\n\n\n";
    let rows: [(&str, &str, &[&str]); 7] = [
        (
            "argument",
            "_export(_fetch.__module__, \"fetch\", _fetch)\n",
            &[],
        ),
        (
            "keyword",
            "_export(name=\"fetch\", f=_fetch, module_name=_fetch.__module__)\n",
            &[],
        ),
        (
            "handed_on",
            "_more(_fetch.__module__, \"fetch\", _fetch)\n",
            &[],
        ),
        (
            "getattr",
            "owner = getattr(_fetch, \"__module__\")\n_export(owner, \"fetch\", _fetch)\n",
            &[],
        ),
        (
            "only_read",
            "_log(_fetch.__module__, \"fetch\")\n",
            &["pkg.fetch"],
        ),
        (
            "imported_by_keyword",
            "_import(_fetch.__module__, \"fetch\", _fetch)\n",
            &[],
        ),
        // The helper stores on the string itself, which is no module.
        (
            "receiver",
            "_put(_fetch.__module__, \"fetch\", _fetch)\n",
            &["pkg.fetch"],
        ),
    ];
    for (row, call, gone) in rows {
        let p = package(&format!("public_api_named_{row}"));
        p.write("pkg/__init__.py", "def fetch():\n    return 1\n");
        write_snapshot(&p);
        p.write("pkg/__init__.py", &format!("{HELPERS}{call}"));
        assert_eq!(targets(&p), gone, "{row}");
    }
}

#[test]
fn a_store_of_a_test_module_through_a_library_class_binds_nothing_for_users() {
    const PATCH: &str = "from types import SimpleNamespace\n\n\ndef patch(obj: \
                         SimpleNamespace):\n    obj.close = print\n";
    const REGISTER: &str =
        "import sys\n\nfrom pkg._registry import keep\n\nkeep(sys.modules[__name__])\n";
    let rows: [(&str, &str, &[&str]); 2] = [
        ("tests", "tests/test_patch.py", &["pkg.close"]),
        ("production", "pkg/_patch.py", &[]),
    ];
    for (row, path, gone) in rows {
        let p = package(&format!("public_api_library_store_{row}"));
        p.write(
            "pkg/_registry.py",
            "SEEN = []\n\n\ndef keep(module):\n    SEEN.append(module)\n",
        )
        .write(path, PATCH)
        .write(
            "pkg/__init__.py",
            &format!("{REGISTER}\n\ndef close():\n    return 1\n"),
        );
        write_snapshot(&p);
        p.write("pkg/__init__.py", REGISTER);
        assert_eq!(targets(&p), gone, "{row}");
    }
}

#[test]
fn a_hook_table_copied_from_a_display_lists_its_names() {
    let run = |row: &str, before: &str, after: &str| {
        let hook = "\n\ndef __getattr__(name):\n    if name in _LAZY:\n        from pkg import \
                    _impl\n\n        return getattr(_impl, name)\n    raise \
                    AttributeError(name)\n";
        let p = package(&format!("public_api_table_{row}"));
        p.write(
            "pkg/_impl.py",
            "class Engine:\n    pass\n\n\nclass Loader:\n    pass\n",
        )
        .write("pkg/__init__.py", &format!("{before}{hook}"));
        write_snapshot(&p);
        p.write("pkg/__init__.py", &format!("{after}{hook}"));
        targets(&p)
    };
    let copies = [
        ("frozenset_of_tuple", "frozenset((NAMES))"),
        ("frozenset_of_list", "frozenset([NAMES])"),
        ("set_of_tuple", "set((NAMES))"),
        ("tuple_of_list", "tuple([NAMES])"),
    ];
    for (row, table) in copies {
        let table = |names: &str| format!("_LAZY = {}\n", table.replace("NAMES", names));
        let got = run(row, &table("\"Engine\", \"Loader\""), &table("\"Loader\","));
        assert_eq!(got, ["pkg.Engine"], "{row}");
    }
    // The display gets a name before the copy, or the copy itself does.
    let grown = [
        (
            "display_grown",
            "_names = {\"Loader\"}\n_names.add(\"Engine\")\n_LAZY = frozenset(_names)\n",
        ),
        (
            "display_grown_by_a_function",
            "_names = [\"Loader\"]\n\n\ndef _add():\n    \
             _names.append(\"Engine\")\n\n\n_add()\n_LAZY = frozenset(_names)\n",
        ),
        (
            "display_grown_and_its_name_bound_again",
            "_names = {\"Loader\"}\n_names.add(\"Engine\")\n_LAZY = \
             frozenset(_names)\n_names = None\n",
        ),
        (
            "copy_grown",
            "_LAZY = set((\"Loader\",))\n_LAZY.add(\"Engine\")\n",
        ),
    ];
    for (row, after) in grown {
        let got = run(row, "_LAZY = frozenset({\"Engine\", \"Loader\"})\n", after);
        assert_eq!(got, Vec::<String>::new(), "{row}");
    }
}

#[test]
fn an_all_the_module_dir_returns_is_as_written() {
    let run = |row: &str, code: &str| {
        let p = package(&format!("public_api_dir_{row}"));
        let module = |names: &str| {
            format!(
                "def fetch():\n    return 1\n\n\ndef close():\n    return 2\n\n\n__all__ = [{names}]\n{code}"
            )
        };
        p.write("pkg/__init__.py", &module("\"fetch\", \"close\""));
        write_snapshot(&p);
        if code.contains("_names") {
            p.write(
                "pkg/_names.py",
                "import pkg\n\nnames = pkg.__dir__()\nnames.append(\"close\")\n",
            );
        }
        p.write("pkg/__init__.py", &module("\"fetch\""));
        targets(&p)
    };
    let dir = "\n\ndef __dir__():\n    return __all__\n";
    assert_eq!(run("returned", dir), ["pkg.close"]);
    // The module calls it and gets the list, or another module does.
    let changed = format!("{dir}\n\n__dir__().append(\"close\")\n");
    assert_eq!(run("changed", &changed), Vec::<String>::new());
    let elsewhere = format!("{dir}\n\nfrom pkg import _names\n");
    assert_eq!(run("changed_elsewhere", &elsewhere), Vec::<String>::new());
    let by_name = "\n\ndef __dir__():\n    return globals().get(\"__all__\", [])\n";
    assert_eq!(run("by_name", by_name), ["pkg.close"]);
    let by_name = format!("{by_name}\n\nfrom pkg import _names\n");
    assert_eq!(
        run("by_name_changed_elsewhere", &by_name),
        Vec::<String>::new()
    );
    let own = format!("{dir}\n\nimport sys\nsys.modules[__name__].__dir__().append(\"close\")\n");
    assert_eq!(run("changed_by_itself", &own), Vec::<String>::new());
    let assigned = "\n\ndef _listed():\n    return globals()[\"__all__\"]\n\n\n__dir__ = \
                    _listed\nfrom pkg import _names\n";
    assert_eq!(run("assigned", assigned), Vec::<String>::new());
    // The other module gets a list of its own.
    let copied = "\n\ndef __dir__():\n    return sorted(__all__)\n\n\nfrom pkg import _names\n";
    assert_eq!(run("copied", copied), ["pkg.close"]);
    let joined = "\n\ndef __dir__():\n    if len(__all__) > 3:\n        return [n for n in \
                  __all__]\n    names = list(globals())\n    names += __all__\n    return \
                  names\n\n\nfrom pkg import _names\n";
    assert_eq!(run("joined", joined), ["pkg.close"]);
    let chosen = "\n\ndef __dir__():\n    return sorted(__all__) if len(__all__) > 3 else \
                  [*__all__]\n\n\nfrom pkg import _names\n";
    assert_eq!(run("chosen", chosen), ["pkg.close"]);
    assert_eq!(run("no_dir", "\n\nfrom pkg import _names\n"), ["pkg.close"]);
}

#[test]
fn a_hook_returning_a_class_other_modules_use_serves_the_names_it_tests() {
    let module = |names: &str| {
        format!(
            "class _Engine:\n    pass\n\n\ndef __getattr__(name):\n    if name in \
             ({names}):\n        return _Engine\n    raise AttributeError(name)\n"
        )
    };
    let rows: [(&str, &str, &[&str]); 2] = [
        (
            "used",
            "from pkg import _Engine\n\nmade = [_Engine]\nmade.append(_Engine())\n",
            &["pkg.Loader"],
        ),
        ("hook_bound", "import pkg\n\npkg.__getattr__ = print\n", &[]),
    ];
    for (row, user, gone) in rows {
        let p = package(&format!("public_api_hook_class_{row}"));
        p.write("pkg/__init__.py", &module("\"Engine\", \"Loader\""));
        write_snapshot(&p);
        p.write("pkg/_user.py", user);
        p.write("pkg/__init__.py", &module("\"Engine\","));
        assert_eq!(targets(&p), gone, "{row}");
    }
}

#[test]
fn a_hook_table_another_module_changes_serves_any_name() {
    const HOOK: &str = "\n\ndef __getattr__(name):\n    if name in _LAZY:\n        from pkg import \
                        _impl\n\n        return getattr(_impl, name)\n    raise \
                        AttributeError(name)\n";
    const IMPL: &str = "class Engine:\n    pass\n\n\nclass Loader:\n    pass\n";
    let none: &[&str] = &[];
    let rows = [
        (
            "set",
            "_LAZY = {\"Loader\"}\n",
            "pkg._LAZY.add(\"Engine\")",
            none,
        ),
        (
            "dict",
            "_LAZY = {\"Loader\": 1}\n",
            "pkg._LAZY[\"Engine\"] = 1",
            none,
        ),
        (
            "copy",
            "_LAZY = set((\"Loader\",))\n",
            "pkg._LAZY.add(\"Engine\")",
            none,
        ),
        // The other module runs before the copy.
        (
            "copied_display",
            "_names = [\"Loader\"]\nfrom pkg import _patch\n\n_LAZY = frozenset(_names)\n",
            "pkg._names.append(\"Engine\")",
            none,
        ),
        (
            "read",
            "_LAZY = {\"Loader\"}\n",
            "print(sorted(pkg._LAZY))",
            &["pkg.Engine"],
        ),
    ];
    for (row, table, patch, gone) in rows {
        let p = package(&format!("public_api_hook_patched_{row}"));
        p.write("pkg/_impl.py", IMPL);
        p.write(
            "pkg/__init__.py",
            &format!("_LAZY = {{\"Engine\", \"Loader\"}}\n{HOOK}"),
        );
        write_snapshot(&p);
        p.write("pkg/_patch.py", &format!("import pkg\n\n{patch}\n"));
        p.write(
            "pkg/__init__.py",
            &format!("{table}from pkg import _patch\n{HOOK}"),
        );
        assert_eq!(targets(&p), gone, "{row}");
    }
}
