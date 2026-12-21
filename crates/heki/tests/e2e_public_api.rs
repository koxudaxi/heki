//! `IMP107` (`public-api-removed`) and the public interface `heki snapshot --write` records, end
//! to end through the real binary: each kind of report, the changes no call notices, and the
//! cases heki cannot decide, which stay silent.

mod common;

use common::{Project, heki_command, run_python};
use serde_json::Value;

/// A project distributing the package `pkg` (its `[project]` name) with `IMP107` selected.
fn package(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
    );
    p
}

fn write_snapshot(p: &Project) {
    let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 0, "{stderr}");
}

fn snapshot(p: &Project) -> Value {
    serde_json::from_str(&p.read(".heki-summary-snapshot.json")).unwrap()
}

/// The `IMP107` reports of `heki check` with `args`, as (path, line, target, message): the
/// heuristic ones, which a default check leaves out, only with `--heuristic`.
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

/// What `IMP107` reports of either tier: nothing only where heki decides nothing is lost, or
/// cannot tell.
fn targets(p: &Project) -> Vec<String> {
    let reports = imp107(p, &["--heuristic"]);
    reports.into_iter().map(|(_, _, t, _)| t).collect()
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
            &format!(
                "[project]\nname = \"pkg\"\nrequires-python = \">={python}\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n"
            ),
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
            &format!(
                "[project]\nname = \"pkg\"\nrequires-python = \">={python}\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n"
            ),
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

/// The `IMP107` reports of a check that lists heuristic reports, as (target, certainty, message).
fn tiers(p: &Project) -> Vec<(String, String, String)> {
    let (code, stdout, stderr) = p.heki(&["check", "--heuristic", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let text = |d: &Value, key: &str| d[key].as_str().unwrap().to_owned();
    (diags.iter())
        .filter(|d| d["rule_code"] == "IMP107")
        .map(|d| (text(d, "target"), text(d, "certainty"), text(d, "message")))
        .collect()
}

/// Whether Python runs the import `statement` at the root of `p`, or raises `ImportError`.
fn imports(p: &Project, statement: &str) -> bool {
    let probe = format!(
        "try:\n    {statement}\nexcept ImportError:\n    print(\"fails\")\nelse:\n    print(\"works\")\n"
    );
    p.write("probe.py", &probe);
    run_python(&p.dir, "probe.py").trim() == "works"
}

const FETCH_AND_CLOSE: &str = "\
__all__ = [\"fetch\", \"close\"]


def fetch():
    return 1


def close():
    return 2
";

/// `FETCH_AND_CLOSE` once `close` is gone from the `__all__` and the body.
const FETCH_ONLY: &str = "__all__ = [\"fetch\"]\n\n\ndef fetch():\n    return 1\n";

const CLOSE: &str = "def close():\n    return 2\n";

#[test]
fn a_name_out_of_all_is_exact_only_where_its_import_fails() {
    // Each row: the code after `FETCH_ONLY`, the other files, and whether `from pkg import
    // close` still works, which Python confirms.
    let hook = |name: &str| {
        format!(
            "def __getattr__(name):\n    if name == \"{name}\":\n        return 1\n    raise \
             AttributeError(name)\n"
        )
    };
    let close_hook = hook("close");
    let other_hook = hook("open");
    let rows: &[(&str, &str, Files<'_>, bool)] = &[
        ("gone", "", &[], false),
        (
            "local",
            "def _f():\n    close = 1\n    return close\n",
            &[],
            false,
        ),
        ("annotated", "close: int\n", &[], false),
        (
            "for_type_checkers",
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg._impl import close\n",
            &[("pkg/_impl.py", CLOSE)],
            false,
        ),
        ("other_hook", &other_hook, &[], false),
        // Code that names no module of the package patches whatever module it is given.
        (
            "another_module_patches",
            "",
            &[(
                "pkg/_patch.py",
                "import importlib\n\n\ndef patch(module, name, value):\n    setattr(importlib.import_module(module), name, value)\n",
            )],
            false,
        ),
        (
            "star_without_it",
            "from pkg._impl import *\n",
            &[(
                "pkg/_impl.py",
                "__all__ = [\"fetch\"]\n\n\ndef fetch():\n    return 1\n\n\ndef close():\n    return 2\n",
            )],
            false,
        ),
        (
            "another_alias",
            "import sys\n\nfrom pkg import _impl\n\nsys.modules[\"pkg.closed\"] = _impl\n",
            &[("pkg/_impl.py", "")],
            false,
        ),
        (
            "another_alias_in_an_update",
            "import sys\n\nfrom pkg import _impl\n\nsys.modules.update({\"pkg.closed\": _impl})\n",
            &[("pkg/_impl.py", "")],
            false,
        ),
        (
            "deleted_last",
            "from pkg._impl import close\n\n_close = close\ndel close\n",
            &[("pkg/_impl.py", CLOSE)],
            false,
        ),
        (
            "deleted_there_and_in_a_function",
            "from pkg._impl import close\n\n\ndef _drop():\n    global close\n    del close\n\n\ndel close\n",
            &[("pkg/_impl.py", CLOSE)],
            false,
        ),
        (
            "deleted_on_one_path",
            "import os\nfrom pkg._impl import close\n\nif os.environ.get(\"HEKI_DROP\"):\n    del close\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        (
            "deleted_and_bound_again_in_a_function",
            "from pkg._impl import close\n\n\ndef _again():\n    global close\n    close = 1\n\n\ndel close\n_again()\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        (
            "deleted_and_bound_again",
            "from pkg._impl import close\n\ndel close\nclose = 1\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        (
            "deleted_and_served",
            "from pkg._impl import close\n\n_close = close\ndel close\n\n\ndef __getattr__(name):\n    if name == \"close\":\n        return _close\n    raise AttributeError(name)\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        (
            "deleted_and_set_on_itself",
            "import sys\n\nfrom pkg._impl import close\n\n_close = close\ndel close\nsetattr(sys.modules[__name__], \"close\", _close)\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        // A finder serves modules, which the name never was.
        (
            "a_finder",
            "import sys\n\n\nclass _Moved:\n    @staticmethod\n    def find_spec(name, path, target=None):\n        return None\n\n\nsys.meta_path.append(_Moved)\n",
            &[],
            false,
        ),
        (
            "alias_in_sys_modules",
            "import sys\n\nfrom pkg import _impl\n\nsys.modules[\"pkg.close\"] = _impl\n",
            &[("pkg/_impl.py", "")],
            true,
        ),
        (
            "alias_in_an_update",
            "import sys\n\nfrom pkg import _impl\n\nsys.modules.update({\"pkg.close\": _impl})\n",
            &[("pkg/_impl.py", "")],
            true,
        ),
        ("defined", CLOSE, &[], true),
        (
            "on_one_path",
            "import sys\n\nif sys.argv:\n    close = 1\n",
            &[],
            true,
        ),
        (
            "imported",
            "from pkg._impl import close\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        (
            "star_imported",
            "from pkg._impl import *\n",
            &[("pkg/_impl.py", CLOSE)],
            true,
        ),
        (
            "star_outside",
            "from pkg._impl import *\n",
            &[("pkg/_impl.py", "from os import *\n")],
            true,
        ),
        ("served", &close_hook, &[], true),
        (
            "any_served",
            "def __getattr__(name):\n    return name\n",
            &[],
            true,
        ),
        (
            "set_on_itself",
            "import sys\n\nsetattr(sys.modules[__name__], \"close\", fetch)\n",
            &[],
            true,
        ),
        // An enumeration binds its members in the module defining it, under names no statement
        // spells.
        (
            "published_by_a_decorator",
            "import enum\n\n\n@enum.global_enum\nclass _Command(enum.IntFlag):\n    close = 1\n",
            &[],
            true,
        ),
        (
            "published_by_a_renamed_decorator",
            "from enum import IntFlag\nfrom enum import global_enum as publish\n\n\n@publish\nclass _Command(IntFlag):\n    close = 1\n",
            &[],
            true,
        ),
        (
            "published_by_a_call",
            "import enum\n\n\nclass _Command(enum.IntFlag):\n    close = 1\n\n\nenum.global_enum(_Command)\n",
            &[],
            true,
        ),
        (
            "published_by_an_imported_call",
            "from enum import IntFlag, global_enum\n\n_Command = IntFlag(\"_Command\", \"close\")\nglobal_enum(_Command)\n",
            &[],
            true,
        ),
        (
            "published_by_a_conversion",
            "import enum\n\nfrom pkg import _impl\n\nenum.IntEnum._convert_(\"_Command\", __name__, lambda name: name == \"close\", source=_impl)\n",
            &[("pkg/_impl.py", "close = 1\n")],
            true,
        ),
        (
            "published_by_a_conversion_by_keyword",
            "import enum\n\nfrom pkg import _impl\n\nenum.IntEnum._convert_(\"_Command\", module=__name__, filter=lambda name: name == \"close\", source=_impl)\n",
            &[("pkg/_impl.py", "close = 1\n")],
            true,
        ),
        (
            "converted_for_another_module",
            "import enum\n\nfrom pkg import _impl\n\nenum.IntEnum._convert_(\"_Command\", \"pkg._impl\", lambda name: name == \"close\", source=_impl)\n",
            &[("pkg/_impl.py", "close = 1\n")],
            false,
        ),
        (
            "published_where_it_is_defined",
            "import enum\n\nfrom pkg._impl import Command\n\nenum.global_enum(Command)\n",
            &[(
                "pkg/_impl.py",
                "import enum\n\n\nclass Command(enum.IntFlag):\n    close = 1\n",
            )],
            false,
        ),
        (
            "decorated_in_another_module",
            "from pkg._impl import Command\n",
            &[(
                "pkg/_impl.py",
                "import enum\n\n\n@enum.global_enum\nclass Command(enum.IntFlag):\n    close = 1\n",
            )],
            false,
        ),
        (
            "another_class",
            "import sys\nimport types\n\n\nclass _Module(types.ModuleType):\n    close = 1\n\n\n\
             sys.modules[__name__].__class__ = _Module\n",
            &[],
            true,
        ),
        ("submodule", "", &[("pkg/close.py", "")], true),
        (
            "directory_of_modules",
            "",
            &[("pkg/close/run.py", "")],
            true,
        ),
        (
            "searched_elsewhere",
            "import os\n\n__path__.append(os.path.join(__path__[0], \"_more\"))\n",
            &[("pkg/_more/close.py", "")],
            true,
        ),
    ];
    for (row, code, more, works) in rows {
        let p = package(&format!("public_api_left_{row}"));
        p.write("pkg/__init__.py", FETCH_AND_CLOSE);
        write_snapshot(&p);
        p.write("pkg/__init__.py", &format!("{FETCH_ONLY}\n\n{code}"));
        for (path, text) in *more {
            p.write(path, text);
        }
        let (certainty, message) = match works {
            true => (
                "heuristic",
                "the `__all__` of `pkg` does not list `close`, which the summary snapshot \
                 records: `from pkg import *` leaves it out, while `from pkg import close` may \
                 still work",
            ),
            false => (
                "exact",
                "`pkg` no longer exports `close`, which the summary snapshot records",
            ),
        };
        let report = ["pkg.close", certainty, message].map(str::to_owned);
        assert_eq!(tiers(&p), [report.into()], "{row}");
        // Selecting an opt-in rule shows heuristic warnings too, while only exact reports fail it.
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, i32::from(!works), "{row}: {stdout}{stderr}");
        assert_eq!(imports(&p, "from pkg import close"), *works, "{row}");
    }
}

#[test]
fn a_name_without_an_all_is_exact_only_where_its_import_fails() {
    const FETCH: &str = "def fetch():\n    return 1\n";
    // Each row: the package and its other files before and after, whether the import still
    // works, and what the report says.
    let exported = "from pkg._impl import close as close\n";
    let implementation = ("pkg/_impl.py", CLOSE);
    let submodule = ("pkg/close.py", "");
    let gone = "`pkg` no longer exports `close`, which the summary snapshot records";
    let rows: &[(&str, &str, &str, Files<'_>, bool, &str)] = &[
        ("gone", exported, "", &[implementation], false, gone),
        (
            "plain_import",
            exported,
            "from pkg._impl import close\n",
            &[implementation],
            true,
            "`pkg` only imports `close`, which the summary snapshot records as part of its \
             interface: type checkers read a plain import as private to the module",
        ),
        (
            "submodule",
            "from pkg import close as close\n",
            "",
            &[submodule],
            true,
            "`pkg` no longer binds `close`, which the summary snapshot records: `from pkg import \
             close` finds only the submodule, and `pkg.close` works only once some code has \
             imported it",
        ),
        (
            "searched_elsewhere",
            exported,
            "import os\n\n__path__.append(os.path.join(__path__[0], \"_more\"))\n",
            &[implementation, ("pkg/_more/close.py", "")],
            true,
            "`pkg` no longer binds `close`, which the summary snapshot records, and code of the \
             project, or its build, may change what imports find: `from pkg import close` may \
             still work",
        ),
    ];
    for (row, before, after, more, works, message) in rows {
        let p = package(&format!("public_api_unlisted_{row}"));
        for (path, text) in *more {
            p.write(path, text);
        }
        p.write("pkg/__init__.py", &format!("{before}\n\n{FETCH}"));
        write_snapshot(&p);
        p.write("pkg/__init__.py", &format!("{after}\n\n{FETCH}"));
        let certainty = if *works { "heuristic" } else { "exact" };
        let report = ["pkg.close", certainty, message].map(str::to_owned);
        assert_eq!(tiers(&p), [report.into()], "{row}");
        assert_eq!(imports(&p, "from pkg import close"), *works, "{row}");
    }
}

#[test]
fn a_name_of_a_module_that_is_no_package_is_exact_unless_it_binds_a_path() {
    for (row, code, works) in [
        ("plain", "", false),
        (
            "searched",
            "import os\n\n__path__ = [os.path.join(os.path.dirname(__file__), \"_more\")]\n",
            true,
        ),
    ] {
        let p = package(&format!("public_api_path_{row}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/_more/close.py", "")
            .write("pkg/util.py", FETCH_AND_CLOSE);
        write_snapshot(&p);
        p.write("pkg/util.py", &format!("{FETCH_ONLY}\n\n{code}"));
        let certainty = if works { "heuristic" } else { "exact" };
        let found: Vec<(String, String)> = tiers(&p).into_iter().map(|(t, c, _)| (t, c)).collect();
        let report = ["pkg.util.close", certainty].map(str::to_owned);
        assert_eq!(found, [report.into()], "{row}");
        assert_eq!(imports(&p, "from pkg.util import close"), works, "{row}");
    }
}

#[test]
fn a_gone_module_is_exact_only_where_its_import_fails() {
    const ALIAS: &str =
        "import sys\n\nfrom pkg import _impl\n\nsys.modules[\"pkg.util\"] = _impl\n";
    const GONE: &str = "the public module `pkg.util`, which the summary snapshot records, is gone";
    const MAY_WORK: &str = "the public module `pkg.util`, which the summary snapshot records, has \
                            no file any more, and code of the project, or its build, may change \
                            what imports find: `import pkg.util` may still work";
    const EMPTY: &str = "the public module `pkg.util`, which the summary snapshot records, is gone \
                         from the files heki checks, and `import pkg.util` may still work: it \
                         gives a namespace package with none of its names, or a module heki does \
                         not read, such as an extension module";
    const SYS: &str = "import sys\n\nfrom pkg import _impl\n\n";
    const FINDER: &str = "\
import importlib.machinery
import importlib.util
import sys


class _Moved:
    def find_spec(self, name, path, target=None):
        if name != \"pkg.util\":
            return None
        return importlib.util.spec_from_file_location(name, path[0] + \"/_impl.py\")


sys.meta_path.insert(0, _Moved())
";
    let slugify = "def slugify(text):\n    return text\n";
    let sys = |code: &str| format!("{SYS}{code}\n");
    // Each row: the package after `pkg/util.py` is gone, the files written beside it, and
    // whether the module is still found, which Python confirms.
    let gone: [(&str, String, Files<'_>); 18] = [
        ("gone", String::new(), &[]),
        // Nothing the package loads runs the alias.
        ("not_loaded", String::new(), &[("pkg/_compat.py", ALIAS)]),
        (
            "for_type_checkers",
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from pkg import _compat\n"
                .to_owned(),
            &[("pkg/_compat.py", ALIAS)],
        ),
        (
            "another_name",
            sys("sys.modules[\"pkg.utils\"] = _impl"),
            &[],
        ),
        (
            "update_of_other_names",
            sys("sys.modules.update({\"pkg.utils\": _impl}, util=_impl)"),
            &[],
        ),
        (
            "its_own_name",
            sys("sys.modules[__name__] = sys.modules[__name__]"),
            &[],
        ),
        (
            "own_name_and_text",
            sys("sys.modules[f\"{__name__}.old\"] = _impl"),
            &[],
        ),
        (
            "own_name_plus_text",
            sys("sys.modules[__name__ + \".old\"] = _impl"),
            &[],
        ),
        (
            "update_by_own_name_and_text",
            sys("sys.modules.update({f\"{__name__}.old\": _impl})"),
            &[],
        ),
        (
            "names_of_a_prefix",
            sys("for name in (\"a\", \"b\"):\n    sys.modules[f\"pkg.old.{name}\"] = _impl"),
            &[],
        ),
        (
            "read",
            sys("print(len(sys.modules), sys.modules.get(\"pkg.util\"))"),
            &[],
        ),
        ("taken_out", sys("sys.modules.pop(\"pkg.util\", None)"), &[]),
        (
            "deleted",
            sys("if \"pkg.util\" in sys.modules:\n    del sys.modules[\"pkg.util\"]"),
            &[],
        ),
        (
            "a_stream",
            sys("for name in (\"stdout\",):\n    print(getattr(sys, name))"),
            &[],
        ),
        ("search_path", sys("sys.path = [*sys.path, \"lib\"]"), &[]),
        (
            "a_filter",
            sys("if sys.version_info >= (4, 0):\n    sys.set_lazy_imports(\"normal\")"),
            &[],
        ),
        (
            "a_string_run",
            sys("exec(\"x = 1\")\nclose = _impl.__class__"),
            &[],
        ),
        (
            "a_module_looked_up",
            "import importlib.util\n\nFAST = importlib.util.find_spec(\"json\") is not None\n"
                .to_owned(),
            &[],
        ),
    ];
    let found: [(&str, String, Files<'_>); 21] = [
        ("alias", ALIAS.to_owned(), &[]),
        (
            "alias_of_an_import",
            "from pkg import _compat\n".to_owned(),
            &[("pkg/_compat.py", ALIAS)],
        ),
        (
            "alias_of_an_import_by_name",
            "import importlib\n\nfor name in (\"pkg._compat\",):\n    importlib.import_module(name)\n"
                .to_owned(),
            &[("pkg/_compat.py", ALIAS)],
        ),
        ("setdefault", sys("sys.modules.setdefault(\"pkg.util\", _impl)"), &[]),
        ("own_prefix", sys("sys.modules[f\"{__name__}.util\"] = _impl"), &[]),
        ("own_name_plus_util", sys("sys.modules[__name__ + \".util\"] = _impl"), &[]),
        (
            "own_prefix_and_a_name",
            sys("for name in (\"util\",):\n    sys.modules[f\"{__name__}.{name}\"] = _impl"),
            &[],
        ),
        (
            "own_name_converted",
            sys("sys.modules[f\"{__name__!s}.util\"] = _impl"),
            &[],
        ),
        (
            "own_name_with_a_format_specification",
            sys("sys.modules[f\"{__name__:s}.util\"] = _impl"),
            &[],
        ),
        (
            "own_name_and_a_variable_text",
            sys("text = \".util\"\nsys.modules[__name__ + text] = _impl"),
            &[],
        ),
        (
            "loop",
            sys("for name in (\"util\",):\n    sys.modules[f\"pkg.{name}\"] = _impl"),
            &[],
        ),
        ("update", sys("sys.modules.update({\"pkg.util\": _impl})"), &[]),
        (
            "update_by_keywords",
            sys("sys.modules.update(**{\"pkg.util\": _impl})"),
            &[],
        ),
        (
            "update_from_a_table_that_grew",
            sys(
                "moved = {\"pkg.utils\": _impl}\nmoved[\"pkg.util\"] = _impl\nsys.modules.update(moved)",
            ),
            &[],
        ),
        (
            "update_from_an_unpacked_table",
            sys("moved = {\"pkg.util\": _impl}\nsys.modules.update({\"pkg.utils\": _impl, **moved})"),
            &[],
        ),
        (
            "helper",
            sys(
                "\ndef _moved(old, new):\n    sys.modules[old] = new\n\n\n_moved(\"pkg.util\", _impl)",
            ),
            &[],
        ),
        (
            "table_returned",
            sys("\ndef _table():\n    return sys.modules\n\n\n_table()[\"pkg.util\"] = _impl"),
            &[],
        ),
        (
            "a_new_table",
            sys("sys.modules = {**sys.modules, \"pkg.util\": _impl}"),
            &[],
        ),
        ("a_finder", FINDER.to_owned(), &[]),
        (
            "searched_elsewhere",
            "import os\n\n__path__.append(os.path.join(__path__[0], \"_more\"))\n".to_owned(),
            &[("pkg/_more/util.py", slugify)],
        ),
        (
            "directory_of_modules",
            String::new(),
            &[("pkg/util/text.py", slugify)],
        ),
    ];
    let rows = (gone.iter().map(|row| (row, false))).chain(found.iter().map(|row| (row, true)));
    for ((row, code, more), works) in rows {
        let p = package(&format!("public_api_module_{row}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/_impl.py", slugify)
            .write("pkg/util.py", slugify);
        write_snapshot(&p);
        std::fs::remove_file(p.dir.join("pkg/util.py")).unwrap();
        p.write("pkg/__init__.py", code);
        for (path, text) in *more {
            p.write(path, text);
        }
        let (certainty, message) = match *row {
            "directory_of_modules" => ("heuristic", EMPTY),
            _ if works => ("heuristic", MAY_WORK),
            _ => ("exact", GONE),
        };
        let found: Vec<_> = (tiers(&p).into_iter())
            .filter(|(target, _, _)| target == "pkg.util")
            .collect();
        let report = ["pkg.util", certainty, message].map(str::to_owned);
        assert_eq!(found, [report.into()], "{row}");
        assert_eq!(imports(&p, "import pkg.util"), works, "{row}");
    }
    // A file in place of the module is the module.
    let p = package("public_api_module_package");
    p.write("pkg/__init__.py", "").write("pkg/util.py", slugify);
    write_snapshot(&p);
    std::fs::remove_file(p.dir.join("pkg/util.py")).unwrap();
    p.write("pkg/util/__init__.py", slugify);
    assert_eq!(tiers(&p), vec![]);
}

#[test]
fn a_directory_left_without_its_init_is_gone_only_when_it_holds_no_file_of_the_project() {
    const LOAD: &str = "def load():\n    return 1\n";
    const HEURISTIC: Option<&str> = Some("heuristic");
    const EXACT: Option<&str> = Some("exact");
    // Each row: the `pkg/data/__init__.py` that goes, the files left, and the report of the module.
    let rows: [(&str, &str, Files<'_>, Option<&str>); 10] = [
        ("data", "", &[("pkg/data/a.csv", "")], None),
        ("data_and_names", LOAD, &[("pkg/data/a.csv", "")], HEURISTIC),
        ("data_below", "", &[("pkg/data/more/a.csv", "")], None),
        ("a_module", "", &[("pkg/data/text.py", LOAD)], None),
        (
            "a_module_and_names",
            LOAD,
            &[("pkg/data/text.py", LOAD)],
            HEURISTIC,
        ),
        ("a_hidden_file", "", &[("pkg/data/.gitkeep", "")], None),
        // heki does not analyze it, and the package still has it.
        ("an_excluded_file", "", &[("pkg/data/a.svg", "")], None),
        // A clean checkout has no directory for these.
        (
            "bytecode",
            LOAD,
            &[("pkg/data/__pycache__/text.pyc", "")],
            EXACT,
        ),
        (
            "ignored",
            LOAD,
            &[("pkg/.ignore", "*.log\n"), ("pkg/data/a.log", "")],
            EXACT,
        ),
        ("nothing", LOAD, &[], EXACT),
    ];
    for (row, init, left, certainty) in rows {
        let p = package(&format!("public_api_directory_{row}"));
        p.write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[tool.heki]\nextend-exclude = [\"*.svg\"]\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/data/__init__.py", init);
        for (path, text) in left {
            p.write(path, text);
        }
        write_snapshot(&p);
        std::fs::remove_file(p.dir.join("pkg/data/__init__.py")).unwrap();
        let found: Vec<_> = (tiers(&p).into_iter())
            .map(|(target, certainty, _)| (target, certainty))
            .collect();
        let report = certainty.map(|c| ("pkg.data".to_owned(), c.to_owned()));
        assert_eq!(found, Vec::from_iter(report), "{row}");
        if certainty != EXACT {
            assert!(imports(&p, "import pkg.data"), "{row}");
        }
    }
}

#[test]
fn a_module_an_extension_module_replaces_is_not_certainly_gone() {
    const RUN: &str = "def run():\n    return 1\n";
    const PROJECT: &str =
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n";
    const HEURISTIC: Option<&str> = Some("heuristic");
    const EXACT: Option<&str> = Some("exact");
    let report = |row: &str, code: &str, left: Files<'_>| {
        let p = package(&format!("public_api_extension_{row}"));
        p.write("pkg/__init__.py", "").write("pkg/fast.py", code);
        write_snapshot(&p);
        std::fs::remove_file(p.dir.join("pkg/fast.py")).unwrap();
        for (path, text) in left {
            p.write(path, text);
        }
        let mut found = tiers(&p).into_iter();
        let report = found.next().map(|(target, certainty, _)| {
            assert_eq!(target, "pkg.fast", "{row}");
            certainty
        });
        assert_eq!(found.next(), None, "{row}");
        report
    };
    // The file beside the package that takes the place of `pkg/fast.py`.
    for (i, (file, certainty)) in [
        ("fast.cpython-312-x86_64-linux-gnu.so", HEURISTIC),
        ("fast.abi3.so", HEURISTIC),
        ("fast.so", HEURISTIC),
        ("fast.cp312-win_amd64.pyd", HEURISTIC),
        ("fast.pyd", HEURISTIC),
        ("fast.pyc", HEURISTIC),
        ("fast.pyx", HEURISTIC),
        ("fast.c", HEURISTIC),
        ("fast.cpp", HEURISTIC),
        ("fast/__init__.abi3.so", HEURISTIC),
        ("fast.pyi", None),
        ("fast.txt", EXACT),
        ("fast_helper.so", EXACT),
        ("fast.so/notes.txt", EXACT),
        ("more/fast.so", EXACT),
    ]
    .into_iter()
    .enumerate()
    {
        let left = [(&*format!("pkg/{file}"), RUN)];
        // What a build writes is often ignored, and Python imports it all the same.
        let left = [left[0], (".ignore", "*.so\n")];
        let found = report(&format!("file_{i}"), RUN, &left);
        assert_eq!(found.as_deref(), certainty, "{file}");
        if certainty == HEURISTIC {
            assert_eq!(report(&format!("empty_{i}"), "", &left), None, "{file}");
        }
    }
    // The build configuration, and nothing in the package.
    let pyproject = |more: &str| format!("{PROJECT}{more}");
    for (row, file, text, certainty) in [
        (
            "maturin",
            "pyproject.toml",
            pyproject("\n[tool.maturin]\nmodule-name = \"pkg.fast\"\n"),
            HEURISTIC,
        ),
        (
            "ext_modules_table",
            "pyproject.toml",
            pyproject(
                "\n[tool.setuptools]\next-modules = [{name = \"pkg.fast\", sources = [\"a.c\"]}]\n",
            ),
            HEURISTIC,
        ),
        (
            "setup_script",
            "setup.py",
            "from setuptools import Extension, setup\n\n\
             setup(ext_modules=[Extension(\"pkg.fast\", [\"src/a.c\"])])\n"
                .to_owned(),
            HEURISTIC,
        ),
        (
            "plain_setup_script",
            "setup.py",
            "from setuptools import setup\n\nsetup()\n".to_owned(),
            EXACT,
        ),
        (
            "plain_build",
            "pyproject.toml",
            pyproject("\n[build-system]\nrequires = [\"setuptools\"]\n"),
            EXACT,
        ),
    ] {
        let found = report(row, RUN, &[(file, &text)]);
        assert_eq!(found.as_deref(), certainty, "{row}");
    }
    // A name the package drops: the extension module of that name, or the build alone.
    for (row, file, certainty) in [
        ("module", "pkg/fast.abi3.so", "heuristic"),
        ("build", "setup.py", "exact"),
    ] {
        let p = package(&format!("public_api_extension_name_{row}"));
        p.write("pkg/__init__.py", "fast = [1]\n");
        write_snapshot(&p);
        p.write("pkg/__init__.py", "")
            .write(file, "# ext_modules\n");
        let found: Vec<_> = (tiers(&p).into_iter())
            .map(|(target, certainty, _)| (target, certainty))
            .collect();
        assert_eq!(found, [("pkg.fast".to_owned(), certainty.to_owned())]);
    }
}

/// However a run names the project, the build configuration read is the project's own, not that
/// of the folder the run starts in or of one above the project.
#[test]
fn the_build_configuration_of_a_gone_module_is_that_of_its_project() {
    const BUILD: &str = "[build-system]\nrequires = [\"maturin\"]\nbuild-backend = \"maturin\"\n";
    for (row, setup, certainty) in [
        ("plain", "setup()\n", "exact"),
        ("built", "setup(ext_modules=[])\n", "heuristic"),
    ] {
        let outer = Project::new(&format!("public_api_build_above_{row}"));
        (outer.write("pyproject.toml", BUILD)).write("side/pyproject.toml", BUILD);
        (outer.write(
            "in/p/pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
        ))
        .write("in/p/setup.py", setup)
        .write("in/p/pkg/__init__.py", "")
        .write("in/p/pkg/fast.py", "def run():\n    return 1\n");
        let root = outer.dir.join("in/p");
        let run = |from: &str, args: &[&str]| {
            let mut command = heki_command();
            command.args(args).current_dir(outer.dir.join(from));
            String::from_utf8(command.output().unwrap().stdout).unwrap()
        };
        run("in/p", &["snapshot", "--write"]);
        std::fs::remove_file(root.join("pkg/fast.py")).unwrap();
        for (from, path) in [
            (".", "in/p"),
            (".", "./in/p"),
            ("side", "../in/p"),
            ("in/p", "."),
            ("in/p/pkg", ".."),
            (".", root.to_str().unwrap()),
        ] {
            let found = run(
                from,
                &["check", "--heuristic", "--output-format", "json", path],
            );
            let found: Vec<Value> = serde_json::from_str(&found).unwrap();
            let found: Vec<_> = (found.iter())
                .filter(|d| d["rule_code"] == "IMP107")
                .map(|d| (d["target"].as_str(), d["certainty"].as_str()))
                .collect();
            let report = (Some("pkg.fast"), Some(certainty));
            assert_eq!(found, [report], "{row}: {path} from {from}");
        }
    }
}

/// A module below another argument than the first is built as its own project says, whatever the
/// project of the first one builds.
#[test]
fn the_build_configuration_of_a_gone_module_of_a_second_project_is_its_own() {
    let outer = Project::new("public_api_build_of_a_second_project");
    for (name, setup) in [("plain", "setup()\n"), ("built", "setup(ext_modules=[])\n")] {
        outer
            .write(
                &format!("{name}/pyproject.toml"),
                "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
            )
            .write(&format!("{name}/setup.py"), setup)
            .write(&format!("{name}/pkg/__init__.py"), "")
            .write(&format!("{name}/pkg/fast.py"), "def run():\n    return 1\n");
        let run = heki_command()
            .args(["snapshot", "--write"])
            .current_dir(outer.dir.join(name))
            .output();
        assert!(run.unwrap().status.success());
        std::fs::remove_file(outer.dir.join(name).join("pkg/fast.py")).unwrap();
    }
    for (first, second, certainty) in [("plain", "built", "heuristic"), ("built", "plain", "exact")]
    {
        let mut command = heki_command();
        command.args(["check", "--heuristic", "--output-format", "json"]);
        command.args([format!("../{first}/setup.py"), "pkg".to_owned()]);
        let found = command
            .current_dir(outer.dir.join(second))
            .output()
            .unwrap();
        let found: Vec<Value> = serde_json::from_slice(&found.stdout).unwrap();
        let found: Vec<_> = (found.iter())
            .filter(|d| d["rule_code"] == "IMP107")
            .map(|d| (d["target"].as_str(), d["certainty"].as_str()))
            .collect();
        assert_eq!(found, [(Some("pkg.fast"), Some(certainty))], "{second}");
    }
}

#[test]
fn a_directory_of_data_files_hides_no_other_loss() {
    const LOAD: &str = "def load():\n    return 1\n";
    // The module below the directory is gone, though importing the directory works.
    let p = package("public_api_directory_module_gone");
    p.write("pkg/__init__.py", "")
        .write("pkg/data/__init__.py", "")
        .write("pkg/data/text.py", LOAD)
        .write("pkg/data/a.csv", "");
    write_snapshot(&p);
    for gone in ["pkg/data/__init__.py", "pkg/data/text.py"] {
        std::fs::remove_file(p.dir.join(gone)).unwrap();
    }
    let message = "the public module `pkg.data.text`, which the summary snapshot records, is gone";
    let report = ["pkg.data.text", "exact", message].map(str::to_owned);
    assert_eq!(tiers(&p), [report.into()]);
    assert!(!imports(&p, "import pkg.data.text"));
    // A name the package drops, which its directory of data files has too.
    for (row, left, certainty) in [
        ("directory", Some("pkg/data/a.csv"), "heuristic"),
        ("none", None, "exact"),
    ] {
        let p = package(&format!("public_api_directory_name_{row}"));
        p.write("pkg/__init__.py", "data = [1]\n");
        if let Some(path) = left {
            p.write(path, "");
        }
        write_snapshot(&p);
        p.write("pkg/__init__.py", "");
        let found: Vec<_> = (tiers(&p).into_iter())
            .map(|(target, certainty, _)| (target, certainty))
            .collect();
        assert_eq!(found, [("pkg.data".to_owned(), certainty.to_owned())]);
        assert_eq!(imports(&p, "from pkg import data"), left.is_some(), "{row}");
    }
}

#[test]
fn a_module_whose_file_the_configuration_leaves_out_is_not_gone() {
    const LOAD: &str = "def load():\n    return 1\n";
    // With and without a recorded package between, and once the file is gone as well.
    for (row, init, left) in [
        ("package", Some("pkg/data/__init__.py"), true),
        ("namespace", None, true),
        ("gone", None, false),
    ] {
        let p = package(&format!("public_api_excluded_module_{row}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/data/a.py", LOAD)
            .write("pkg/data/b.py", LOAD)
            .write("pkg/data/words.csv", "");
        if let Some(init) = init {
            p.write(init, "");
        }
        write_snapshot(&p);
        p.write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[tool.heki]\nextend-exclude = [\"**/b.py\"]\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
        );
        for gone in init.into_iter().chain(["pkg/data/a.py"]) {
            std::fs::remove_file(p.dir.join(gone)).unwrap();
        }
        if !left {
            std::fs::remove_file(p.dir.join("pkg/data/b.py")).unwrap();
        }
        let found: Vec<_> = (tiers(&p).into_iter())
            .map(|(target, certainty, _)| (target, certainty))
            .collect();
        let b = if left { "heuristic" } else { "exact" };
        let report = [("pkg.data.a", "exact"), ("pkg.data.b", b)];
        assert_eq!(found, report.map(|(t, c)| (t.into(), c.into())), "{row}");
        assert!(!imports(&p, "import pkg.data.a"), "{row}");
        assert_eq!(imports(&p, "import pkg.data.b"), left, "{row}");
    }
}

#[test]
fn a_module_below_one_the_configuration_leaves_out_may_come_from_it() {
    let p = package("public_api_below_excluded_module");
    p.write("pkg/__init__.py", "")
        .write("pkg/vendor/__init__.py", "")
        .write("pkg/vendor/lib.py", "def load():\n    return 1\n");
    write_snapshot(&p);
    std::fs::remove_dir_all(p.dir.join("pkg/vendor")).unwrap();
    p.write(
        "pkg/vendor.py",
        "import json\nimport sys\n\nsys.modules[\"pkg.vendor.lib\"] = json\n",
    )
    .write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki]\nextend-exclude = [\"**/vendor.py\"]\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
    );
    assert_eq!(tiers(&p), vec![]);
    assert!(imports(&p, "import pkg.vendor.lib"));
}

#[test]
fn a_directory_is_no_package_where_the_package_searches_elsewhere() {
    let p = package("public_api_directory_not_searched");
    p.write("pkg/__init__.py", "")
        .write("pkg/data/__init__.py", "")
        .write("pkg/data/words.csv", "");
    write_snapshot(&p);
    std::fs::remove_file(p.dir.join("pkg/data/__init__.py")).unwrap();
    assert_eq!(tiers(&p), vec![]);
    assert!(imports(&p, "import pkg.data"));
    p.write(
        "pkg/__init__.py",
        "__path__ = [__path__[0] + \"/plugins\"]\n",
    );
    let found = tiers(&p);
    assert_eq!(found.len(), 1);
    assert_eq!((&*found[0].0, &*found[0].1), ("pkg.data", "heuristic"));
    assert!(!imports(&p, "import pkg.data"));
}

#[test]
fn a_gone_package_is_reported_once_for_the_modules_it_held() {
    let p = package("public_api_package_gone");
    p.write("pkg/__init__.py", "")
        .write("pkg/io/__init__.py", "")
        .write("pkg/io/text.py", "def read(path):\n    return path\n");
    write_snapshot(&p);
    std::fs::remove_dir_all(p.dir.join("pkg/io")).unwrap();
    let message = "the public module `pkg.io`, which the summary snapshot records, is gone";
    let report = ["pkg.io", "exact", message].map(str::to_owned);
    assert_eq!(tiers(&p), [report.into()]);
    assert!(!imports(&p, "import pkg.io.text"));
}

#[test]
fn a_submodule_another_module_stands_in_for_is_still_imported_by_name() {
    const ALIAS: &str =
        "import sys\n\nfrom pkg import _impl\n\nsys.modules[\"pkg.util\"] = _impl\n";
    for (row, code, works) in [("gone", "", false), ("alias", ALIAS, true)] {
        let p = package(&format!("public_api_stand_in_{row}"));
        p.write(
            "pkg/__init__.py",
            "from pkg import util\n\n__all__ = [\"util\"]\n",
        )
        .write("pkg/_impl.py", "")
        .write("pkg/util.py", "");
        write_snapshot(&p);
        std::fs::remove_file(p.dir.join("pkg/util.py")).unwrap();
        p.write("pkg/__init__.py", &format!("{code}\n__all__ = []\n"));
        let certainty = if works { "heuristic" } else { "exact" };
        // The module is gone, and so is the name the package had for it.
        let found: Vec<String> = tiers(&p).into_iter().map(|(_, c, _)| c).collect();
        assert_eq!(found, [certainty, certainty], "{row}");
        assert_eq!(imports(&p, "from pkg import util"), works, "{row}");
    }
}

#[test]
fn a_class_body_that_stores_into_its_namespace_may_keep_a_member() {
    for (row, body, reported) in [
        ("plain", "pass", true),
        ("locals", "locals()[\"close\"] = _close", false),
        (
            "vars",
            "for _name in (\"close\",):\n        vars()[_name] = _close",
            false,
        ),
        ("exec", "exec(\"close = _close\")", false),
        (
            "held",
            "_body = locals()\n    _body[\"close\"] = _close",
            false,
        ),
        ("handed_on", "_fill(locals())", false),
        (
            "read",
            "NAMES = [n for n in locals() if n[0] != \"_\"]",
            true,
        ),
        (
            "read_in_a_loop",
            "for _name, _value in list(vars().items()):\n        _last = _name",
            true,
        ),
        ("slots", "__slots__ = (\"close\",)", false),
        ("slots_of_a_constant", "__slots__ = _SLOTS", false),
        ("slots_added", "__slots__ = (*_SLOTS, \"open\")", false),
        ("other_slots", "__slots__ = [\"open\"]", true),
    ] {
        let p = package(&format!("public_api_body_{row}"));
        p.write(
            "pkg/__init__.py",
            "class Client:\n    def close(self):\n        pass\n",
        );
        write_snapshot(&p);
        p.write(
            "pkg/__init__.py",
            &format!(
                "_SLOTS = (\"close\",)\n\n\ndef _close(self):\n    pass\n\n\ndef \
                 _fill(body):\n    body[\"close\"] = _close\n\n\nclass Client:\n    {body}\n"
            ),
        );
        let expected: &[&str] = if reported { &["pkg.Client.close"] } else { &[] };
        assert_eq!(targets(&p), expected, "{row}");
        p.write(
            "probe.py",
            "from pkg import Client\n\nprint(hasattr(Client, \"close\"))\n",
        );
        let has = run_python(&p.dir, "probe.py");
        assert_eq!(has.trim() == "False", reported, "{row}");
    }
}

#[test]
fn a_function_bound_again_after_its_def_takes_the_calls_of_the_other_object() {
    const WRAPS: &str = "def _any(f):\n    def call(*args, **kwargs):\n        return None\n\n    return call\n\n\n";
    let keeps = "\n\ndef __getattr__(name):\n    if name == \"Client\":\n        \
                 globals()[name] = 1\n        return 1\n    raise AttributeError(name)\n";
    let wrapped = format!("fetch = _any(fetch)\n{keeps}");
    // In a module that stores through `globals()`, the `def` still describes the function, and
    // a statement binding its name again still does not.
    for (row, code, reported) in [
        ("def", "", true),
        ("wrapped", "fetch = _any(fetch)\n", false),
        (
            "other_names",
            "for _name in (\"one\", \"two\"):\n    globals()[_name] = _name\n",
            true,
        ),
        ("beside_a_hook", keeps, true),
        ("wrapped_beside_a_hook", &wrapped, false),
    ] {
        let p = package(&format!("public_api_rebound_{row}"));
        p.write(
            "pkg/__init__.py",
            &format!("{WRAPS}def fetch(url, timeout=None):\n    return url\n"),
        );
        write_snapshot(&p);
        p.write(
            "pkg/__init__.py",
            &format!("{WRAPS}def fetch(url, timeout):\n    return url\n\n\n{code}"),
        );
        let expected: &[&str] = if reported {
            &["pkg.fetch|required:timeout"]
        } else {
            &[]
        };
        assert_eq!(targets(&p), expected, "{row}");
        p.write(
            "probe.py",
            "from pkg import fetch\n\ntry:\n    fetch(\"u\")\nexcept TypeError:\n    print(\"fails\")\n",
        );
        let fails = run_python(&p.dir, "probe.py");
        assert_eq!(fails.trim() == "fails", reported, "{row}");
    }
}

#[test]
fn a_snapshot_that_records_more_than_all_lists_fails_no_run() {
    // Versions before this one could not read some `__all__` lists, and recorded every public
    // name of such a module.
    let p = package("public_api_older");
    p.write("pkg/__init__.py", FETCH_AND_CLOSE);
    write_snapshot(&p);
    let recorded = p.read(".heki-summary-snapshot.json");
    p.write(
        "pkg/__init__.py",
        &FETCH_AND_CLOSE.replace(", \"close\"]", "]"),
    );
    p.write(".heki-summary-snapshot.json", &recorded);
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("IMP107 (public-api-removed) [warning, heuristic]"),
        "{stdout}{stderr}"
    );
}

#[test]
fn a_module_below_one_put_in_sys_modules_is_found_on_its_path() {
    for (row, code, works) in [
        ("gone", "", false),
        (
            "alias",
            "import sys\n\nfrom pkg import _new\n\nsys.modules[\"pkg._old\"] = _new\n",
            true,
        ),
        // `pkg` is the project's own: what its name gives in `sys.modules` searches its directory.
        (
            "own_package",
            "import sys\n\nsys.modules[\"pkg\"] = sys.modules[__name__]\n",
            false,
        ),
    ] {
        let p = package(&format!("public_api_below_{row}"));
        p.write("pkg/__init__.py", "")
            .write("pkg/_new/__init__.py", "")
            .write("pkg/_new/util.py", "")
            .write("pkg/_old/__init__.py", "")
            .write("pkg/_old/util.py", "");
        write_snapshot(&p);
        let recorded = p.read(".heki-summary-snapshot.json");
        let mut recorded: Value = serde_json::from_str(&recorded).unwrap();
        recorded["api"]["modules"]["pkg._old.util"] = Value::Array(vec![]);
        p.write(".heki-summary-snapshot.json", &recorded.to_string());
        std::fs::remove_dir_all(p.dir.join("pkg/_old")).unwrap();
        p.write("pkg/__init__.py", code);
        let certainty = if works { "heuristic" } else { "exact" };
        let found: Vec<(String, String)> = tiers(&p).into_iter().map(|(t, c, _)| (t, c)).collect();
        let report = ["pkg._old.util", certainty].map(str::to_owned);
        assert_eq!(found, [report.into()], "{row}");
        assert_eq!(imports(&p, "import pkg._old.util"), works, "{row}");
    }
}

#[test]
fn a_hook_reading_tables_bound_past_type_checking_serves_their_keys_alone() {
    // The lazy package of a generated client: a type checker reads the imports, and the hook
    // reads a dict of the exports and a set of the modules of a private folder it loads.
    let init = |names: &[&str], submodules: &str, more: &str| {
        let imports: String = (names.iter())
            .map(|n| format!("    from pkg._{n} import {n} as {n}\n"))
            .collect();
        let exports: String = (names.iter())
            .map(|n| format!("        \"{n}\": (\"pkg._{n}\", \"{n}\"),\n"))
            .collect();
        format!(
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n{imports}else:\n    \
             _EXPORTS = {{\n{exports}    }}\n    _SUBMODULES = {submodules}\n{more}\n    def \
             __getattr__(name):\n        import importlib\n\n        if name in \
             _EXPORTS:\n            module, attr = _EXPORTS[name]\n            value = \
             getattr(importlib.import_module(module), attr)\n        elif name in \
             _SUBMODULES:\n            value = importlib.import_module(f\"._ext.{{name}}\", \
             __name__)\n        else:\n            raise AttributeError(name)\n        \
             globals()[name] = value\n        return value\n\n\n__all__ = {names:?}\n"
        )
    };
    let patch = "import pkg\n\npkg._SUBMODULES.add(\"close\")\n";
    let set = "{\"parts\"}";
    let rows: [(&str, &str, &str, Files<'_>, bool); 10] = [
        ("set", set, "", &[], false),
        ("frozenset", "frozenset({\"parts\"})", "", &[], false),
        ("tuple", "(\"parts\",)", "", &[], false),
        ("holds_it", "{\"parts\", \"close\"}", "", &[], true),
        ("added", set, "    _SUBMODULES.add(\"close\")\n", &[], true),
        (
            "added_by_a_function",
            set,
            "\n    def _add(name):\n        _SUBMODULES.add(name)\n\n    _add(\"close\")\n",
            &[],
            true,
        ),
        (
            "added_under_its_second_name",
            "_names = {\"parts\"}",
            "\n    def _add(name):\n        _names.add(name)\n\n    _add(\"close\")\n",
            &[],
            true,
        ),
        (
            "added_after_the_branch",
            set,
            "\n_SUBMODULES.add(\"close\")\nif not TYPE_CHECKING:\n",
            &[],
            true,
        ),
        (
            "added_by_a_helper",
            set,
            "\n    def _add(names):\n        names.add(\"close\")\n\n    _add(_SUBMODULES)\n",
            &[],
            true,
        ),
        (
            "added_elsewhere",
            set,
            "    from pkg import _patch\n",
            &[("pkg/_patch.py", patch)],
            true,
        ),
    ];
    for (row, submodules, more, files, served) in rows {
        let p = package(&format!("public_api_lazy_{row}"));
        p.write("pkg/_fetch.py", "def fetch():\n    return 1\n")
            .write("pkg/_close.py", CLOSE)
            .write("pkg/_ext/__init__.py", "")
            .write("pkg/_ext/parts.py", "")
            .write("pkg/_ext/close.py", "")
            .write(
                "pkg/__init__.py",
                &init(&["fetch", "close"], "{\"parts\"}", ""),
            );
        write_snapshot(&p);
        p.write("pkg/__init__.py", &init(&["fetch"], submodules, more));
        for (path, text) in files {
            p.write(path, text);
        }
        let certainty = if served { "heuristic" } else { "exact" };
        let found: Vec<(String, String)> = tiers(&p).into_iter().map(|(t, c, _)| (t, c)).collect();
        let report = ["pkg.close", certainty].map(str::to_owned);
        assert_eq!(found, [report.into()], "{row}");
        assert_eq!(imports(&p, "from pkg import close"), served, "{row}");
    }
    // The other spellings of the test: the attribute of `typing`, and a body of its own for what
    // runs.
    for (row, test, spelled) in [
        (
            "attribute",
            "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n",
            "import typing\n\nif typing.TYPE_CHECKING:\n",
        ),
        (
            "negated",
            "else:\n    _EXPORTS",
            "if not TYPE_CHECKING:\n    _EXPORTS",
        ),
    ] {
        let p = package(&format!("public_api_lazy_{row}"));
        let code = |names: &[&str]| {
            let code = init(names, set, "");
            assert!(code.contains(test), "{row}: {code}");
            code.replace(test, spelled)
        };
        p.write("pkg/_fetch.py", "def fetch():\n    return 1\n")
            .write("pkg/_close.py", CLOSE)
            .write("pkg/__init__.py", &code(&["fetch", "close"]));
        write_snapshot(&p);
        p.write("pkg/__init__.py", &code(&["fetch"]));
        let found: Vec<(String, String)> = tiers(&p).into_iter().map(|(t, c, _)| (t, c)).collect();
        let report = ["pkg.close", "exact"].map(str::to_owned);
        assert_eq!(found, [report.into()], "{row}");
        assert!(!imports(&p, "from pkg import close"), "{row}");
    }
}

#[test]
fn a_hook_table_code_changes_through_another_name_leaves_its_names_open() {
    let hook = "\n\ndef __getattr__(name):\n    if name in _LAZY:\n        from pkg import \
                _impl\n\n        return getattr(_impl, name)\n    raise AttributeError(name)\n";
    let add = "\n\ndef _add(names):\n    names[\"close\"] = 1\n";
    let rows: [(&str, &str, bool); 6] = [
        ("alone", "_LAZY = {\"fetch\": 1}\n_names = {}\n", false),
        ("second_target", "_LAZY = _names = {\"fetch\": 1}\n", true),
        (
            "bound_to_it",
            "_names = {\"fetch\": 1}\n_LAZY = _names\n",
            true,
        ),
        (
            "bound_to_another",
            "_LAZY = {\"fetch\": 1}\n_names = _LAZY\n",
            true,
        ),
        (
            "another_handed_on",
            "_LAZY = {\"fetch\": 1}\n_names = {}\n",
            false,
        ),
        ("handed_on", "_LAZY = {\"fetch\": 1}\n", true),
    ];
    for (row, tables, served) in rows {
        let p = package(&format!("public_api_held_{row}"));
        let call = match row {
            "another_handed_on" => "\n\n_add(_names)\n",
            "handed_on" => "\n\n_add(_LAZY)\n",
            _ => "\n\ndef _more():\n    _names[\"close\"] = 1\n\n\n_more()\n",
        };
        p.write("pkg/_impl.py", "fetch = 1\nclose = 2\n").write(
            "pkg/__init__.py",
            &format!("_LAZY = {{\"fetch\": 1, \"close\": 2}}\n{hook}"),
        );
        write_snapshot(&p);
        p.write("pkg/__init__.py", &format!("{tables}{add}{call}{hook}"));
        let exact: Vec<String> = (tiers(&p).into_iter())
            .filter(|(_, certainty, _)| certainty == "exact")
            .map(|(target, ..)| target)
            .collect();
        assert_eq!(exact.is_empty(), served, "{row}: {exact:?}");
        assert_eq!(imports(&p, "from pkg import close"), served, "{row}");
    }
    // Another module changes the table through its second name, also where the hook keeps what
    // it serves.
    let keeps = "\n\ndef __getattr__(name):\n    if name in _LAZY:\n        from pkg import \
                 _impl\n\n        value = getattr(_impl, name)\n        globals()[name] = value\n        \
                 return value\n    raise AttributeError(name)\n";
    for (row, hook, registry, served) in [
        ("its_second_name", hook, "_LAZY", true),
        ("another_table", hook, "{}", false),
        ("its_second_name_kept", keeps, "_LAZY", true),
        ("another_table_kept", keeps, "{}", false),
        ("the_dict_of_its_proxy", hook, "{\"fetch\": 1}", true),
        ("another_table_than_its_proxy", hook, "{}", false),
    ] {
        let proxy = |of: &str| format!("_LAZY = MappingProxyType({of})\n");
        let tables = match row {
            "the_dict_of_its_proxy" => format!(
                "from types import MappingProxyType\n\n_registry = {registry}\n{}",
                proxy("_registry")
            ),
            "another_table_than_its_proxy" => format!(
                "from types import MappingProxyType\n\n_registry = {registry}\n{}",
                proxy("{\"fetch\": 1}")
            ),
            _ => format!("_LAZY = {{\"fetch\": 1}}\n_registry = {registry}\n"),
        };
        let p = package(&format!("public_api_held_elsewhere_{row}"));
        p.write("pkg/_impl.py", "fetch = 1\nclose = 2\n")
            .write("pkg/_more.py", "")
            .write(
                "pkg/__init__.py",
                &format!("_LAZY = {{\"fetch\": 1, \"close\": 2}}\n{hook}"),
            );
        write_snapshot(&p);
        p.write(
            "pkg/_more.py",
            "import pkg\n\npkg._registry[\"close\"] = 1\n",
        )
        .write(
            "pkg/__init__.py",
            &format!("{tables}\nfrom pkg import _more\n{hook}"),
        );
        let exact = (tiers(&p).iter()).any(|(_, certainty, _)| certainty == "exact");
        assert_eq!(exact, !served, "{row}");
        assert_eq!(imports(&p, "from pkg import close"), served, "{row}");
    }
}

#[test]
fn an_existing_snapshot_does_not_enable_imp107_without_selection() {
    let p = Project::new("public_api_opt_in_only");
    p.write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write(
            "pkg/__init__.py",
            "def fetch():\n    return 1\n\ndef close():\n    return 2\n",
        );
    write_snapshot(&p);
    p.write("pkg/__init__.py", "def fetch():\n    return 1\n");

    // Plain `check`, `--select ALL`, and `--select IMP` stay silent when `IMP107` is not selected.
    for args in [&[][..], &["--select", "ALL"], &["--select", "IMP"]] {
        let mut cmd = vec!["check", "--output-format", "json"];
        cmd.extend_from_slice(args);
        let (code, stdout, stderr) = p.heki(&cmd);
        assert_eq!(code, 0, "{args:?}: {stdout}{stderr}");
        assert_eq!(stdout.trim(), "[]", "{args:?}: {stdout}");
    }

    // Passing `--snapshot` without selecting `IMP107` or `MUT103` exits with code 2.
    let (code, _, stderr) = p.heki(&["check", "--snapshot", ".heki-summary-snapshot.json"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("neither `MUT103` nor `IMP107` is enabled"),
        "{stderr}"
    );

    // Explicit selection runs `IMP107` and reports the removed export.
    let (code, stdout, stderr) =
        p.heki(&["check", "--select", "IMP107", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(diags.len(), 1, "{stdout}");
    assert_eq!(diags[0]["rule_code"], "IMP107");
    assert_eq!(diags[0]["target"], "pkg.close");

    // `heki recommend` advises selecting `IMP107` directly without overwriting the existing
    // snapshot, and handles unread root snapshots cleanly for `MUT103`.
    let (code, stdout, stderr) = p.heki(&["recommend"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("IMP107: a snapshot file exists at the project root"),
        "{stdout}"
    );
    assert!(stdout.contains("without overwriting it"), "{stdout}");
    assert!(
        stdout.contains("MUT103: a snapshot file exists at the project root: select `MUT103`"),
        "{stdout}"
    );

    // Selecting `IMP107` loads the API-only root snapshot, so `MUT103` reports that it holds no
    // effect summaries rather than claiming it can compare immediately.
    let (code, stdout, stderr) = p.heki(&["recommend", "--extend-select", "IMP107"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("MUT103: the root snapshot holds no effect summaries"),
        "{stdout}"
    );

    // Colored output paints the backticked selection instructions in snapshot advice with the
    // shared stylesheet.
    let (code, colored, stderr) = p.heki(&["recommend", "--color", "always"]);
    assert_eq!(code, 0, "{colored}{stderr}");
    assert!(
        colored.contains("\x1b[96m`IMP107`\x1b[0m"),
        "expected colored code span in snapshot advice: {colored:?}"
    );

    // An explicit `--snapshot PATH` (including one with spaces or a leading hyphen) carries a
    // shell-safe option in the advice, reports missing effect summaries for `MUT103`, and respects
    // `ignore`.
    let snap_name = "base revision.json";
    std::fs::rename(
        p.dir.join(".heki-summary-snapshot.json"),
        p.dir.join(snap_name),
    )
    .unwrap();
    let (code, stdout, stderr) = p.heki(&[
        "recommend",
        "--extend-select",
        "MUT103",
        "--snapshot",
        snap_name,
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("--select IMP107 --snapshot 'base revision.json'"),
        "{stdout}"
    );
    assert!(
        !stdout.contains("run `heki snapshot --write`, then select it"),
        "{stdout}"
    );
    let (code, stdout, stderr) = p.heki(&[
        "recommend",
        "--extend-select",
        "IMP107",
        "--snapshot",
        snap_name,
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("MUT103: the supplied snapshot holds no effect summaries"),
        "{stdout}"
    );
    let (code, stdout, stderr) = p.heki(&[
        "recommend",
        "--select",
        "MUT103",
        "--ignore",
        "IMP",
        "--snapshot",
        snap_name,
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("IMP107: the configuration ignores it."),
        "{stdout}"
    );
    let hyphen_snap = "-old.json";
    std::fs::rename(p.dir.join(snap_name), p.dir.join(hyphen_snap)).unwrap();
    let (code, stdout, stderr) =
        p.heki(&["recommend", "--select", "MUT103", "--snapshot=-old.json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("--select IMP107 --snapshot=-old.json"),
        "{stdout}"
    );
    // A config file literally named `--snapshot` is not mistaken for the `--snapshot` flag.
    p.write("--snapshot", "");
    let (code, stdout, stderr) = p.heki(&[
        "recommend",
        "--select",
        "MUT103",
        "--config=--snapshot",
        "--snapshot=-old.json",
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("--select IMP107 --snapshot=-old.json"),
        "{stdout}"
    );
    std::fs::remove_file(p.dir.join("--snapshot")).unwrap();

    // With a snapshot that records effect summaries (`MUT103` enabled when written), both root and
    // explicit snapshot advice recommend selecting `MUT103` directly.
    let with_fx = Project::new("public_api_recommend_with_effects_snapshot");
    with_fx
        .write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"MUT103\"]\n",
        )
        .write("pkg/__init__.py", "def add(xs):\n    xs.append(1)\n");
    write_snapshot(&with_fx);
    with_fx.write("pyproject.toml", "[project]\nname = \"pkg\"\n");
    let (code, stdout, stderr) = with_fx.heki(&["recommend", "--select", "IMP107"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("MUT103: a snapshot file exists at the project root: select `MUT103`"),
        "{stdout}"
    );
    let fx_name = "effects base.json";
    std::fs::rename(
        with_fx.dir.join(".heki-summary-snapshot.json"),
        with_fx.dir.join(fx_name),
    )
    .unwrap();
    let (code, stdout, stderr) =
        with_fx.heki(&["recommend", "--select", "IMP107", "--snapshot", fx_name]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("--select MUT103 --snapshot 'effects base.json'"),
        "{stdout}"
    );

    // When `IMP107` is explicitly enabled, annotation trials preserve saved API facts: importing
    // `collections.abc.Sequence` would turn a removed public `Sequence` from exact to heuristic,
    // so `heki recommend --extend-select IMP107 --focus types --diff` withholds the edit.
    // Conversely, when only `MUT103` is enabled, the snapshot is loaded while `IMP107` stays
    // excluded from discovery, so the `Sequence` edit is offered.
    let trial = Project::new("public_api_recommend_trial_preserves_imp107");
    trial
        .write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write(
            "pkg/__init__.py",
            "class Sequence:\n    pass\n\n\ndef total(xs: list[int]) -> int:\n    return len(xs)\n",
        );
    write_snapshot(&trial);
    trial.write(
        "pkg/__init__.py",
        "def total(xs: list[int]) -> int:\n    return len(xs)\n",
    );
    let (code, diff, stderr) = trial.heki(&[
        "recommend",
        "--extend-select",
        "IMP107",
        "--focus",
        "types",
        "--diff",
    ]);
    assert_eq!(code, 0, "{diff}{stderr}");
    assert!(
        !diff.contains("Sequence"),
        "expected recommend trial with IMP107 enabled to withhold Sequence import: {diff}"
    );
    let (code, diff, stderr) = trial.heki(&[
        "recommend",
        "--extend-select",
        "MUT103",
        "--focus",
        "types",
        "--diff",
    ]);
    assert_eq!(code, 0, "{diff}{stderr}");
    assert!(
        diff.contains("Sequence"),
        "expected recommend trial without IMP107 to offer Sequence import: {diff}"
    );
}
