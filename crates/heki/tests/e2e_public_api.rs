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
