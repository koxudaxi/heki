//! Which imports `IMP201` reports, and in which tier. A report is exact when each import on its way
//! is a statement that loads one file of the project whenever it is said to run. A doubt about one
//! (a call, a name the package binds too, two files of one name, a branch) never removes a report
//! of an `import-boundaries` contract: it makes the report heuristic.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

struct Case {
    name: &'static str,
    contracts: &'static str,
    /// Each file after a line `# path`.
    files: &'static str,
    /// Every report: the file, the line, the target, and `exact`, the cause that keeps the report
    /// heuristic, or `unresolved` for an `IMP202` report. The list is what the names of the code say
    /// the imports load. Only the last column depends on what heki establishes: a row taken away is
    /// a contract that passes while the code may break it.
    reports: &'static [(&'static str, u64, &'static str, &'static str)],
}

/// The cause that keeps the `IMP201` report at `line` of `path` heuristic.
fn cause(open: &Value, path: &str, line: u64) -> String {
    let causes: BTreeSet<&str> = (open["reports"].as_array().unwrap().iter())
        .filter(|r| r["rule"] == "IMP201" && r["path"] == path && r["line"] == line)
        .flat_map(|r| r["open_premises"].as_array().unwrap())
        .map(|p| p["cause"].as_str().unwrap())
        .collect();
    causes.into_iter().collect::<Vec<_>>().join(", ")
}

#[test]
fn a_doubt_about_an_import_makes_its_report_heuristic_and_never_removes_it() {
    for case in CASES {
        let p = Project::new(&format!("import_proof_{}", case.name));
        let head = "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n";
        p.write("pyproject.toml", &format!("{head}{}", case.contracts));
        for file in case.files.split("# ").skip(1) {
            let (path, text) = file.split_once('\n').unwrap();
            p.write(path, text);
        }
        let (code, out, err) = p.heki(&["check", "--output-format", "json"]);
        assert_eq!(
            code,
            i32::from(!case.reports.is_empty()),
            "{}: {err}",
            case.name
        );
        let reports: Vec<Value> = serde_json::from_str(&out).unwrap();
        let (_, open, err) = p.heki(&["dump-open-premises"]);
        let open: Value = serde_json::from_str(&open).unwrap_or_else(|e| panic!("{e}: {err}"));
        let mut found: Vec<(String, u64, String, String)> = (reports.iter())
            .filter(|d| d["rule_code"].as_str().unwrap().starts_with("IMP"))
            .map(|d| {
                let (path, line) = (d["path"].as_str().unwrap(), d["line"].as_u64().unwrap());
                let tier = match (d["rule_code"].as_str(), d["certainty"].as_str()) {
                    (Some("IMP202"), _) => "unresolved".to_owned(),
                    (_, Some("exact")) => "exact".to_owned(),
                    _ => cause(&open, path, line),
                };
                (
                    path.to_owned(),
                    line,
                    d["target"].as_str().unwrap().to_owned(),
                    tier,
                )
            })
            .collect();
        found.sort();
        let expected: Vec<(String, u64, String, String)> = (case.reports.iter())
            .map(|&(path, line, target, tier)| {
                (path.to_owned(), line, target.to_owned(), tier.to_owned())
            })
            .collect();
        assert_eq!(found, expected, "{}", case.name);
    }
}

const CASES: &[Case] = &[
    Case {
        name: "statements",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
type-checking = "report"
"#,
        files: r#"# target/__init__.py
VALUE = 1
# target/deep/__init__.py
# target/deep/mod.py
def run() -> None: ...
# use/__init__.py
# use/near/__init__.py
# use/near/sub.py
# use/module.py
import sys
from typing import TYPE_CHECKING

import target
import target.deep.mod
import target.deep.mod as other
from target import VALUE
from target import deep
from target.deep import mod as last, mod
from target.deep.mod import run
from target.deep.mod import *
from . import near
from .near import sub
from .near.sub import missing

if sys.platform == "win32":
    import target.deep
else:
    from target.deep import mod

if TYPE_CHECKING:
    from target.deep.mod import run as typed


class Holder:
    import target


def load() -> object:
    from target.deep import mod

    return mod


async def load_later() -> object:
    try:
        import target.deep
    finally:
        print()
    return target
"#,
        reports: &[
            ("use/module.py", 4, "target", "exact"),
            ("use/module.py", 5, "target.deep.mod", "exact"),
            ("use/module.py", 6, "target.deep.mod", "exact"),
            ("use/module.py", 7, "target.VALUE", "exact"),
            ("use/module.py", 8, "target.deep", "exact"),
            ("use/module.py", 9, "target.deep.mod", "exact"),
            ("use/module.py", 9, "target.deep.mod", "exact"),
            ("use/module.py", 10, "target.deep.mod.run", "exact"),
            ("use/module.py", 11, "target.deep.mod", "exact"),
            ("use/module.py", 13, "use.near.sub", "exact"),
            (
                "use/module.py",
                14,
                "use.near.sub.missing",
                "package-or-submodule",
            ),
            ("use/module.py", 17, "target.deep", "conditional-import"),
            ("use/module.py", 19, "target.deep.mod", "conditional-import"),
            (
                "use/module.py",
                22,
                "target.deep.mod.run",
                "conditional-import",
            ),
            ("use/module.py", 26, "target", "conditional-import"),
            ("use/module.py", 30, "target.deep.mod", "exact"),
            ("use/module.py", 37, "target.deep", "conditional-import"),
        ],
    },
    Case {
        name: "names_of_the_package",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "nothing"
importers = ["use_*"]
forbid-imports = ["<project>"]
"#,
        files: r#"# assigned/__init__.py
sub = 1
# assigned/sub.py
# use_assigned.py
from assigned import sub
# imported/__init__.py
from json import dumps as sub
# imported/sub.py
# use_imported.py
from imported import sub
# itself/__init__.py
from . import sub
# itself/sub.py
# use_itself.py
from itself import sub
# defined/__init__.py
def sub() -> None: ...
# defined/sub.py
# use_defined.py
from defined import sub
# classed/__init__.py
class sub: ...
# classed/sub.py
# use_classed.py
from classed import sub
# guarded/__init__.py
import sys

if sys.platform == "win32":
    sub = 1
# guarded/sub.py
# use_guarded.py
from guarded import sub
# tried/__init__.py
try:
    from json import loads as sub
except ImportError:
    pass
# tried/sub.py
# use_tried.py
from tried import sub
# typed/__init__.py
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from json import dumps as sub
# typed/sub.py
# use_typed.py
from typed import sub
# typed_value/__init__.py
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    sub: int = 1
# typed_value/sub.py
# use_typed_value.py
from typed_value import sub
# deleted/__init__.py
from . import sub

del sub
# deleted/sub.py
# use_deleted.py
from deleted import sub
# later/__init__.py
import json

VALUE = json.dumps(1)
sub = VALUE
# later/sub.py
# use_later.py
from later import sub
# looped/__init__.py
for sub in range(3):
    pass
# looped/sub.py
# use_looped.py
from looped import sub
# declared/__init__.py
def bind() -> None:
    global sub
    sub = 1


bind()
# declared/sub.py
# use_declared.py
from declared import sub
# stored/__init__.py
globals()["sub"] = 1
# stored/sub.py
# use_stored.py
from stored import sub
# hooked/__init__.py
def __getattr__(name: str) -> int:
    if name == "other":
        return 1
    raise AttributeError(name)
# hooked/sub.py
# use_hooked.py
from hooked import sub
# hook_imported/__init__.py
from json import dumps as __getattr__
# hook_imported/sub.py
# use_hook_imported.py
from hook_imported import sub
# hook_typed/__init__.py
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    def __getattr__(name: str) -> int: ...
# hook_typed/sub.py
# use_hook_typed.py
from hook_typed import sub
# starred/__init__.py
from .names import *
# starred/names.py
OTHER = 1
# starred/sub.py
# use_starred.py
from starred import sub
# star_outside/__init__.py
from math import *
# star_outside/sub.py
# use_star_outside.py
from star_outside import sub
# patched/__init__.py
# patched/sub.py
# use_patched.py
from patched import sub
# system/__init__.py
# system/__name__.py
# use_system.py
from system import __name__
# patch.py
import patched

patched.sub = 1
# free/__init__.py
import free.sub
from json import dumps

other = dumps(1)
# free/sub.py
# use_free.py
from free import sub
"#,
        reports: &[
            ("use_assigned.py", 1, "assigned.sub", "package-or-submodule"),
            ("use_classed.py", 1, "classed.sub", "package-or-submodule"),
            ("use_declared.py", 1, "declared.sub", "package-or-submodule"),
            ("use_defined.py", 1, "defined.sub", "package-or-submodule"),
            ("use_deleted.py", 1, "deleted.sub", "package-or-submodule"),
            ("use_free.py", 1, "free.sub", "exact"),
            ("use_guarded.py", 1, "guarded.sub", "package-or-submodule"),
            (
                "use_hook_imported.py",
                1,
                "hook_imported.sub",
                "package-or-submodule",
            ),
            (
                "use_hook_typed.py",
                1,
                "hook_typed.sub",
                "package-or-submodule",
            ),
            ("use_hooked.py", 1, "hooked.sub", "package-or-submodule"),
            ("use_imported.py", 1, "imported.sub", "package-or-submodule"),
            ("use_itself.py", 1, "itself.sub", "package-or-submodule"),
            ("use_later.py", 1, "later.sub", "package-or-submodule"),
            ("use_looped.py", 1, "looped.sub", "package-or-submodule"),
            ("use_patched.py", 1, "patched.sub", "package-or-submodule"),
            (
                "use_star_outside.py",
                1,
                "star_outside.sub",
                "package-or-submodule",
            ),
            ("use_starred.py", 1, "starred.sub", "package-or-submodule"),
            ("use_stored.py", 1, "stored.sub", "package-or-submodule"),
            (
                "use_system.py",
                1,
                "system.__name__",
                "package-or-submodule",
            ),
            ("use_tried.py", 1, "tried.sub", "package-or-submodule"),
            ("use_typed.py", 1, "typed.sub", "package-or-submodule"),
            (
                "use_typed_value.py",
                1,
                "typed_value.sub",
                "package-or-submodule",
            ),
        ],
    },
    Case {
        name: "package_or_submodule",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-packages"
importers = ["use_*"]
forbid-imports = ["pkg", "plain", "ext", "hook", "pkg.space.*"]
"#,
        files: r#"# pkg/__init__.py
from typing import TYPE_CHECKING

import json

if json.dumps(1):
    data = 1

name = json.dumps(1)
folder = 1
module = 1

if TYPE_CHECKING:
    typed = 1
# pkg/folder/inner.py
# pkg/typed/inner.py
# pkg/module.py
# pkg/data/example.txt
# pkg/space/sub.py
# pkg/patch.py
from pkg import space

space.sub = 1
# plain.py
if __name__ != "plain":
    value = 1
# hook/__init__.py
def __getattr__(name: str) -> int:
    if name == "sub":
        return 1
    raise AttributeError(name)
# hook/sub.py
# use_name.py
from pkg import name
# use_data.py
from pkg import data
# use_space.py
from pkg.space import sub
# use_plain.py
from plain import value
# use_unbound.py
from plain import unbound
# use_folder.py
from pkg import folder
# use_typed.py
from pkg import typed
# use_module.py
from pkg import module
# use_missing.py
from pkg import missing
# use_hook.py
from hook import sub
"#,
        reports: &[
            ("use_data.py", 1, "pkg.data", "package-or-submodule"),
            ("use_folder.py", 1, "pkg.folder", "package-or-submodule"),
            ("use_hook.py", 1, "hook.sub", "package-or-submodule"),
            ("use_missing.py", 1, "pkg.missing", "package-or-submodule"),
            ("use_module.py", 1, "pkg.module", "package-or-submodule"),
            ("use_name.py", 1, "pkg.name", "exact"),
            ("use_plain.py", 1, "plain.value", "exact"),
            ("use_space.py", 1, "pkg.space.sub", "package-or-submodule"),
            ("use_typed.py", 1, "pkg.typed", "package-or-submodule"),
            ("use_unbound.py", 1, "plain.unbound", "package-or-submodule"),
        ],
    },
    Case {
        name: "imports_by_name_and_reads",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
module-reads = "report"
"#,
        files: r#"# target.py
VALUE = 1
# pkg/__init__.py
# pkg/sub.py
# loaders.py
from importlib import import_module

load = import_module
# use_calls.py
import importlib
import sys
from importlib import import_module

from loaders import load

NAME = "target"


def run(flag: bool) -> object:
    importlib.import_module("target")
    import_module(NAME)
    __import__("target")
    load("target")
    importlib.import_module("target" if flag else "pkg.sub")
    return sys.modules["target"]


def close(flag: bool) -> object:
    name = "target"
    try:
        if flag:
            return None
        name = "json"
    finally:
        importlib.import_module(name)
    return name
# use_reads.py
import pkg


def run() -> object:
    print(pkg.sub)
    return getattr(pkg, "sub")
# bridge.py
import target as exported
# use_bridge.py
from bridge import exported
"#,
        reports: &[
            ("use_bridge.py", 1, "target", "module-read"),
            ("use_calls.py", 11, "target", "import-by-name"),
            ("use_calls.py", 12, "target", "import-by-name"),
            ("use_calls.py", 13, "target", "import-by-name"),
            ("use_calls.py", 14, "target", "import-by-name"),
            ("use_calls.py", 15, "pkg.sub|target", "import-by-name"),
            ("use_calls.py", 16, "target", "module-read"),
            ("use_calls.py", 26, "target", "import-by-name"),
            ("use_reads.py", 5, "pkg.sub", "module-read"),
            ("use_reads.py", 6, "pkg.sub", "module-read"),
        ],
    },
    Case {
        name: "files_of_a_name",
        contracts: r#"[tool.heki]
src = ["src", "other"]

[[tool.heki.import-boundaries]]
name = "no-project-module"
importers = ["use_*"]
forbid-imports = ["<project>", "json"]
"#,
        files: r#"# src/one.py
# src/typed.py
# src/typed.pyi
# src/compiled.pyi
def run() -> None: ...
# src/twice.py
# other/twice.py
# src/both.py
# src/both/__init__.py
# src/pkg/__init__.py
# src/pkg/mod.py
# other/pkg/__init__.py
# src/split/__init__.py
# src/split/here.py
# other/split/there.py
# src/spread/here.py
# other/spread/there.py
# src/stubbed/__init__.pyi
# src/stubbed/mod.py
# src/queue.py
# src/use_files.py
import one
import typed
import compiled
import twice
import both
import pkg.mod
import split.here
import split.there
import spread.here
from spread import there
import stubbed.mod
import queue
import json
"#,
        reports: &[
            ("src/use_files.py", 1, "one", "exact"),
            ("src/use_files.py", 2, "typed", "no-one-file"),
            ("src/use_files.py", 3, "compiled", "no-one-file"),
            ("src/use_files.py", 4, "twice", "no-one-file"),
            ("src/use_files.py", 5, "both", "no-one-file"),
            ("src/use_files.py", 6, "pkg.mod", "no-one-file"),
            ("src/use_files.py", 7, "split.here", "exact"),
            ("src/use_files.py", 8, "split.there", "no-one-file"),
            ("src/use_files.py", 9, "spread.here", "exact"),
            ("src/use_files.py", 10, "spread.there", "no-one-file"),
            ("src/use_files.py", 11, "stubbed.mod", "no-one-file"),
            ("src/use_files.py", 12, "queue", "no-one-file"),
            ("src/use_files.py", 13, "json", "outside-the-project"),
        ],
    },
    Case {
        name: "names_beside_the_importer",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "nothing"
importers = ["tests.*", "app.*"]
forbid-imports = ["<project>"]
"#,
        files: r#"# utils.py
# shared.py
# tools/__init__.py
# app/__init__.py
# app/utils.py
# app/main.py
import utils
# tests/utils.py
# tests/tools/run.py
# tests/test_top.py
import utils
import shared
import tools
# tests/unit/__init__.py
import utils
# tests/unit/test_deep.py
import utils
import shared
from . import missing
"#,
        reports: &[
            ("app/main.py", 1, "utils", "no-one-file"),
            ("tests/test_top.py", 1, "utils", "no-one-file"),
            ("tests/test_top.py", 2, "shared", "exact"),
            ("tests/test_top.py", 3, "tools", "no-one-file"),
            ("tests/unit/__init__.py", 1, "utils", "no-one-file"),
            ("tests/unit/test_deep.py", 1, "utils", "no-one-file"),
            ("tests/unit/test_deep.py", 2, "shared", "exact"),
            (
                "tests/unit/test_deep.py",
                3,
                "tests.unit.missing",
                "package-or-submodule",
            ),
        ],
    },
    Case {
        name: "a_script_beside_its_modules",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "nothing"
importers = ["tools.*", "typed.*", "use"]
forbid-imports = ["<project>"]
"#,
        files: r#"# helper.py
# tools.py
# tools/helper.py
# tools/run.py
import helper
# typed/__init__.pyi
# typed/helper.py
# typed/run.py
import helper
# __main__/__init__.py
# __main__/part.py
# use.py
import __main__
import helper
import __main__.part
"#,
        reports: &[
            ("tools/run.py", 1, "helper", "no-one-file"),
            ("typed/run.py", 1, "helper", "no-one-file"),
            ("use.py", 1, "__main__", "no-one-file"),
            ("use.py", 2, "helper", "exact"),
            ("use.py", 3, "__main__.part", "no-one-file"),
        ],
    },
    Case {
        name: "source_roots_below_a_package",
        contracts: r#"[tool.heki]
src = [".", "pkg/src", "other/addons"]

[[tool.heki.import-boundaries]]
name = "nothing"
importers = ["use_*"]
forbid-imports = ["<project>"]
"#,
        files: r#"# pkg/__init__.py
# pkg/src/pkg/mod.py
# pkg/mod/data.py
# other/__init__.py
import sys

if sys.platform == "win32":
    addons = 1
    value = 1
# other/addons/plugin.py
# use_mod.py
import pkg.mod
# use_addons.py
from other import addons
from other import value
"#,
        reports: &[
            ("use_addons.py", 1, "other.addons", "package-or-submodule"),
            ("use_addons.py", 2, "other.value", "package-or-submodule"),
            ("use_mod.py", 1, "pkg.mod", "no-one-file"),
        ],
    },
    Case {
        name: "search_paths_of_a_package",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "json", "target.*", "*.sub", "*.sub.*"]
unresolved = "report"
"#,
        files: r#"# extended/__init__.py
import pkgutil

__path__ = pkgutil.extend_path(__path__, __name__)
# extended/sub.py
# moved/__init__.py
import sys

if sys.platform == "win32":
    __path__.insert(0, "windows")
# moved/sub.py
# use_extended.py
from extended import sub
import extended.sub
# use_moved.py
from moved import sub
import moved.sub
"#,
        reports: &[
            ("use_extended.py", 1, "extended.sub", "exact"),
            ("use_extended.py", 2, "extended.sub", "exact"),
            ("use_moved.py", 1, "moved.sub", "unresolved"),
            ("use_moved.py", 2, "*", "unresolved"),
        ],
    },
    Case {
        name: "names_python_mangles",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "*__impl", "*__impl.*", "*__dunder__", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# __impl.py
def run() -> None: ...
# _Loader__impl.py
def run() -> None: ...
# __dunder__.py
# pkg/__init__.py
# pkg/__impl/__init__.py
def run() -> None: ...
# pkg/__impl/deep.py
def run() -> None: ...
# pkg/use_near.py
class Loader:
    from .__impl import run
# use/__init__.py
# use/__impl.py
def run() -> None: ...
# use/module.py
class Loader:
    import __impl
    import __dunder__
    from __impl import run
    from pkg import __impl as other
    from .__impl import run as near
    import pkg.__impl
    from pkg.__impl.deep import run as deep

    def load(self) -> object:
        import __impl

        return __impl


import __impl
import __dunder__
import pkg.__impl
from pkg.__impl.deep import run
"#,
        reports: &[
            ("use/module.py", 2, "__impl", "no-one-file"),
            ("use/module.py", 3, "__dunder__", "conditional-import"),
            ("use/module.py", 4, "__impl.run", "no-one-file"),
            ("use/module.py", 5, "pkg.__impl", "no-one-file"),
            ("use/module.py", 6, "use.__impl.run", "no-one-file"),
            ("use/module.py", 7, "pkg.__impl", "conditional-import"),
            (
                "use/module.py",
                8,
                "pkg.__impl.deep.run",
                "conditional-import",
            ),
            ("use/module.py", 11, "__impl", "no-one-file"),
            ("use/module.py", 16, "__impl", "no-one-file"),
            ("use/module.py", 17, "__dunder__", "exact"),
            ("use/module.py", 18, "pkg.__impl", "exact"),
            ("use/module.py", 19, "pkg.__impl.deep.run", "exact"),
        ],
    },
    Case {
        name: "when_an_import_runs",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# target.py
VALUE = 1
# use_functions.py
def early(flag: bool) -> object:
    if flag:
        return None
    import target

    return target


def branch(flag: bool) -> None:
    if flag:
        import target

        print(target)


def loop() -> None:
    for _ in range(3):
        import target

        print(target)


def tried() -> object:
    try:
        import target
    except ImportError:
        return None
    return target


def whole() -> object:
    class Holder:
        from target import VALUE

    return Holder


def found(items: list[int]) -> object:
    for item in items:
        if item:
            return item
    import target

    return target


def outer() -> object:
    def inner() -> int:
        return 1

    import target

    return inner, target


def checked(flag: bool) -> object:
    if flag:
        raise ValueError
    import target

    return target
# use_lazy.py
import sys

lazy import target
if sys.platform == "win32":
    lazy from target import VALUE


def run() -> object:
    return target
# use_lazy_open.py
lazy import target

print([target for _ in range(3)])
"#,
        reports: &[
            ("use_functions.py", 4, "target", "conditional-import"),
            ("use_functions.py", 11, "target", "conditional-import"),
            ("use_functions.py", 18, "target", "conditional-import"),
            ("use_functions.py", 25, "target", "conditional-import"),
            ("use_functions.py", 33, "target.VALUE", "conditional-import"),
            ("use_functions.py", 42, "target", "conditional-import"),
            ("use_functions.py", 51, "target", "exact"),
            ("use_functions.py", 59, "target", "exact"),
            ("use_lazy.py", 3, "target", "conditional-import"),
            ("use_lazy.py", 5, "target.VALUE", "conditional-import"),
            ("use_lazy_open.py", 1, "target", "conditional-import"),
        ],
    },
    Case {
        name: "files_that_change_the_import_system",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# target.py
# use_path.py
import sys

sys.path.insert(0, "vendor")
import target
# use_plain.py
import sys

FIRST = sys.path[0]
import target
"#,
        reports: &[
            ("use_path.py", 4, "target", "no-one-file"),
            ("use_plain.py", 4, "target", "exact"),
        ],
    },
    Case {
        name: "a_file_that_switches_lazy_imports_on",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# target.py
# settings.py
import sys

sys.set_lazy_imports("all")
# use_target.py
import settings
import target
"#,
        reports: &[("use_target.py", 2, "target", "no-one-file")],
    },
    Case {
        name: "branches_of_a_module_body",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# target.py
VALUE = 1
# use_main.py
if __name__ == "__main__":
    import target
# use_false.py
if False:
    import target
# use_version.py
import sys

if sys.version_info < (3, 8):
    import target
# use_raise.py
raise ImportError("gone")
import target
# use_with.py
import contextlib

with contextlib.suppress(ImportError):
    import json
    import target
# use_try.py
try:
    import target
except ImportError:
    target = None
else:
    from target import VALUE
# use_handler.py
try:
    import json
except ImportError:
    import target
# use_loop.py
for _ in range(2):
    import target
# use_match.py
import sys

match sys.platform:
    case "linux":
        import target
"#,
        reports: &[
            ("use_false.py", 2, "target", "conditional-import"),
            ("use_handler.py", 4, "target", "conditional-import"),
            ("use_loop.py", 2, "target", "conditional-import"),
            ("use_main.py", 2, "target", "conditional-import"),
            ("use_match.py", 5, "target", "conditional-import"),
            ("use_raise.py", 2, "target", "conditional-import"),
            ("use_try.py", 2, "target", "conditional-import"),
            ("use_try.py", 6, "target.VALUE", "conditional-import"),
            ("use_version.py", 4, "target", "conditional-import"),
            ("use_with.py", 5, "target", "conditional-import"),
        ],
    },
    Case {
        name: "steps_of_a_chain",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target-at-import"
importers = ["use_*"]
forbid-imports = ["target.deep", "json"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "no-target-at-all"
importers = ["go_*"]
forbid-imports = ["target.deep"]
reach = "all"
type-checking = "report"
"#,
        files: r#"# target/__init__.py
# target/deep.py
# plain.py
import target.deep
# main.py
if __name__ == "__main__":
    import target.deep
# tried.py
try:
    import target.deep
except ImportError:
    pass
# parent/__init__.py
import target.deep
# parent/mod.py
# starred/__init__.py
from .names import *
# starred/names.py
# starred/sub.py
import target.deep
# twice.py
import target.deep
# twice.pyi
# named.py
import importlib

importlib.import_module("target.deep")
# outside.py
import json
# split/__init__.py
from .item import item
# split/item.py
import target.deep

item = 1
# late.py
def run() -> None:
    import target.deep


def maybe(flag: bool) -> None:
    if flag:
        import target.deep
# rare.py
def maybe(flag: bool) -> None:
    if flag:
        import target.deep
# use_plain.py
import plain
# use_main.py
import main
# use_tried.py
import tried
# use_handled.py
try:
    import plain
except ImportError:
    pass
# use_parent.py
import parent.mod
# use_starred.py
from starred import sub
# use_twice.py
import twice
# use_named.py
import named
# use_outside.py
import outside
# use_split.py
from split import item
# go_late.py
import late
# go_rare.py
import rare
# go_far.py
import use_plain
# go_typed.py
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    import plain
# go_function.py
def run() -> None:
    import plain
"#,
        reports: &[
            ("go_far.py", 1, "target.deep", "exact"),
            ("go_function.py", 2, "target.deep", "exact"),
            ("go_late.py", 1, "target.deep", "conditional-import"),
            ("go_rare.py", 1, "target.deep", "conditional-import"),
            ("go_typed.py", 4, "target.deep", "conditional-import"),
            ("use_handled.py", 2, "target.deep", "conditional-import"),
            ("use_main.py", 1, "target.deep", "conditional-import"),
            ("use_named.py", 1, "target.deep", "import-by-name"),
            ("use_outside.py", 1, "json", "outside-the-project"),
            ("use_parent.py", 1, "target.deep", "exact"),
            ("use_plain.py", 1, "target.deep", "exact"),
            ("use_split.py", 1, "target.deep", "package-or-submodule"),
            ("use_starred.py", 1, "target.deep", "package-or-submodule"),
            ("use_tried.py", 1, "target.deep", "conditional-import"),
            ("use_twice.py", 1, "target.deep", "no-one-file"),
        ],
    },
    Case {
        name: "the_root_is_a_package",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "nothing"
importers = ["use.*"]
forbid-imports = ["<project>"]
"#,
        files: r#"# __init__.py
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from json import dumps as typed
# plain.py
VALUE = 1
# typed.py
# queue.py
# target/__init__.py
# target/deep.py
# use/__init__.py
# use/module.py
from .. import plain
from .. import queue
from .. import typed
from ..plain import VALUE
from ..target import deep
import target.deep
"#,
        reports: &[
            ("use/module.py", 1, "plain", "exact"),
            ("use/module.py", 2, "queue", "exact"),
            ("use/module.py", 3, "typed", "package-or-submodule"),
            ("use/module.py", 4, "plain.VALUE", "exact"),
            ("use/module.py", 5, "target.deep", "exact"),
            ("use/module.py", 6, "target.deep", "no-one-file"),
        ],
    },
    Case {
        name: "the_root_has_a_hook",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# __init__.py
def __getattr__(name: str) -> int:
    return {"target": 3}[name]
# target.py
# use.py
from . import target
"#,
        reports: &[("use.py", 1, "target", "package-or-submodule")],
    },
    Case {
        name: "the_root_has_a_star_import",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "no-target"
importers = ["use", "use.*", "use_*"]
forbid-imports = ["target", "target.*", "*.sub", "*.sub.*"]
"#,
        files: r#"# __init__.py
from math import *
# target.py
# use.py
from . import target
"#,
        reports: &[("use.py", 1, "target", "package-or-submodule")],
    },
    Case {
        name: "kinds_of_contracts",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "leaf"
importers = ["use_leaf"]

[[tool.heki.import-boundaries]]
name = "listed"
importers = ["use_listed"]
allow-imports = ["app"]

[[tool.heki.import-boundaries]]
name = "entries"
importers = ["use_entry"]
entry-packages = ["app"]
forbid-imports = ["<third-party>"]

[[tool.heki.import-boundaries]]
name = "relative"
importers = ["app.*"]
allow-imports = ["<stdlib>"]
relative-imports = ["app.core"]

[[tool.heki.import-boundaries]]
name = "strict"
importers = ["use_strict"]
forbid-imports = ["app.core"]
unresolved = "report"
"#,
        files: r#"# app/__init__.py
from .core import run
# app/core.py
def run() -> None: ...
# app/web.py
from app.core import run
from .core import run as near
# use_leaf.py
import app
import json
# use_listed.py
import app
import app.core
# use_entry.py
from app import run
from app import core
import requests
# use_strict.py
import importlib

from app import core


def load(name: str) -> object:
    from app import missing

    importlib.import_module(name)
    return missing
"#,
        reports: &[
            ("app/web.py", 1, "app.core.run", "exact"),
            ("use_entry.py", 2, "app.core", "exact"),
            ("use_entry.py", 3, "requests", "outside-the-project"),
            ("use_leaf.py", 1, "app", "exact"),
            ("use_leaf.py", 2, "json", "outside-the-project"),
            ("use_listed.py", 2, "app.core", "exact"),
            ("use_strict.py", 3, "app.core", "exact"),
            ("use_strict.py", 9, "*", "unresolved"),
        ],
    },
    Case {
        name: "a_package_and_its_submodule",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "package"
importers = ["use_allowed", "use_allowed_branch"]
forbid-imports = ["pkg"]
allow-imports = ["pkg.allowed"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "both"
importers = ["use_both"]
forbid-imports = ["pkg.*"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "parent"
importers = ["use_parent"]
forbid-imports = ["pkg"]
reach = "import-time"
"#,
        files: r#"# pkg/__init__.py
# pkg/allowed.py
# use_allowed.py
from pkg import allowed
# use_allowed_branch.py
if __debug__:
    from pkg import allowed
# use_both.py
from pkg import allowed
# use_parent.py
import pkg.allowed
"#,
        reports: &[
            ("use_allowed.py", 1, "pkg.allowed", "allowed-submodule"),
            (
                "use_allowed_branch.py",
                2,
                "pkg.allowed",
                "allowed-submodule, conditional-import",
            ),
            ("use_both.py", 1, "pkg.allowed", "exact"),
            ("use_parent.py", 1, "pkg", "exact"),
        ],
    },
    Case {
        name: "contracts_of_one_report",
        contracts: r#"[[tool.heki.import-boundaries]]
name = "loaded"
importers = ["use_loaded_first"]
forbid-imports = ["target.deep"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "reached"
importers = ["use_loaded_first"]
forbid-imports = ["target.deep"]
reach = "all"

[[tool.heki.import-boundaries]]
name = "any"
importers = ["use_any_first"]
forbid-imports = ["target.deep"]
reach = "all"

[[tool.heki.import-boundaries]]
name = "startup"
importers = ["use_any_first"]
forbid-imports = ["target.deep"]
reach = "import-time"

[[tool.heki.import-boundaries]]
name = "alone"
importers = ["use_alone"]
forbid-imports = ["target.deep"]
reach = "import-time"
"#,
        files: r#"# target/__init__.py
# target/deep.py
# between.py
import target.deep
# plain.py
import between


def run() -> None:
    import target.deep
# use_loaded_first.py
import plain
# use_any_first.py
import plain
# use_alone.py
import plain
"#,
        reports: &[
            ("use_alone.py", 1, "target.deep", "exact"),
            ("use_any_first.py", 1, "target.deep", "conditional-import"),
            (
                "use_loaded_first.py",
                1,
                "target.deep",
                "conditional-import",
            ),
        ],
    },
];
