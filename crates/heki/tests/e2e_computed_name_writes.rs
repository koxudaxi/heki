//! Writes under a name heki reads from the calls, and stores through a class object, end to end
//! through the real binary. A write of `self` under a computed name (`setattr(self, key, v)`,
//! `self.__dict__[key] = v`, `del self.__dict__[key]`) is a write on the class of `self`: of
//! each string constant the calls pass for the name (by position, keyword, or handed on through
//! a helper), of each string of a `Literal` the parameter is annotated with, and under a name
//! computed at run time otherwise. A store or deletion through a project class object
//! (`Client.send = f`, `setattr(Client, "send", f)`, `del Client.send`) writes that class
//! attribute, as a patch of it does, and so does a change in place of the container it holds
//! (`Registry.ITEMS.append(x)`).

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[tool.heki.effect-boundaries-defaults]
unresolved = "report"
fail = true
forbid-writes = ["Node.flag", "Node._seen", "Node._kept"]

[[tool.heki.effect-boundaries]]
name = "f"
scopes = ["pkg.m.f*"]
allow-writes = []
"#;

const MODEL: &str = r#"from typing import Annotated, Literal, Optional


class Node:
    flag: bool = False

    def remember(self, key: str, value: object) -> None:
        self.__dict__[key] = value

    def remember_literal(self, key: Literal["_seen", "_kept"], value: object) -> None:
        self.__dict__[key] = value

    def remember_annotated(self, key: Annotated[Literal["_kept"], "doc"], value: object) -> None:
        setattr(self, key, value)

    def put(self, key: str, value: object) -> None:
        setattr(self, key, value)

    def put_optional(self, key: Optional[str], value: object) -> None:
        setattr(self, key, value)

    def remember_quoted(self, key: Literal["_seen", "it's"], value: object) -> None:
        self.__dict__[key] = value

    def forget(self, key: str) -> None:
        del self.__dict__[key]

    def keep(self, key: str, value: object) -> None:
        name = key
        self.__dict__.setdefault(name, value)

    @classmethod
    def configure(cls, key: str, value: object) -> None:
        setattr(cls, key, value)


def relay(node: Node, key: str) -> None:
    node.put(key, 1)


def put_any(obj: object, key: str, value: object) -> None:
    setattr(obj, key, value)


def put_raw(obj, key, value):
    setattr(obj, key, value)


def put_class(kind: type, key: str, value: object) -> None:
    setattr(kind, key, value)
"#;

const USE: &str = r#"from pkg.model import Node, put_any, put_class, put_raw, relay


def f01_dict_key_from_a_constant(node: Node) -> None:
    node.remember("_seen", 1)  # write:_seen


def f02_dict_key_of_a_literal(node: Node) -> None:
    node.remember_literal("_seen", 1)  # write:_seen write:_kept


def f03_setattr_key_of_an_annotated_literal(node: Node) -> None:
    node.remember_annotated("_kept", 1)  # write:_kept


def f04_constant_outside_the_universe(node: Node) -> None:
    node.put("_other", 1)


def f05_key_of_the_scope_function(node: Node, key: str) -> None:
    node.put(key, 1)  # unknown:Node


def f06_constant_by_keyword(node: Node) -> None:
    node.put(value=1, key="flag")  # write:flag


def f07_constant_handed_on_by_a_helper(node: Node) -> None:
    relay(node, "_kept")  # write:_kept


def f08_deletion_of_a_constant(node: Node) -> None:
    node.forget("_seen")  # write:_seen


def f09_setdefault_through_a_copy(node: Node) -> None:
    node.keep("_kept", 1)  # write:_kept


def f10_key_computed_at_run_time(node: Node, prefix: str) -> None:
    node.remember(prefix + "_seen", 1)  # unknown:Node


def f11_unknown_object_named_target(thing: object) -> None:
    put_any(thing, "flag", 1)  # unknown:flag


def f12_unknown_object_other_name(thing: object) -> None:
    put_any(thing, "_other", 1)


def f13_store_through_the_class(node: Node) -> None:
    Node.flag = True  # write:flag


def f14_setattr_on_the_class(node: Node) -> None:
    setattr(Node, "_seen", True)  # write:_seen


def f15_two_calls_two_constants(node: Node) -> None:
    node.put("_seen", 1)  # write:_seen
    node.put("_other", 1)


def f16_optional_is_no_literal(node: Node, key: str) -> None:
    node.put_optional(key, 1)  # unknown:Node


def f17_literal_with_a_quote_names_any(node: Node, key: str) -> None:
    node.remember_quoted(key, 1)  # unknown:Node


def f18_unannotated_object_named_target(thing) -> None:
    put_raw(thing, "flag", 1)  # unknown:flag


def f19_name_on_a_new_object(key: str) -> None:
    Node().put(key, 1)


def f20_class_object_constant() -> None:
    Node.configure("flag", 1)  # write:flag


def f21_class_object_run_time_name(key: str) -> None:
    Node.configure(key, 1)  # class:Node


def f22_class_of_unknown_class_constant() -> None:
    put_class(Node, "flag", 1)  # unknown:flag


def f23_class_of_unknown_class_run_time_name(key: str) -> None:
    put_class(Node, key, 1)  # class:*
"#;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(function, kind)` of every report: `write:<attr>` for a write of `Node.<attr>`,
/// `unknown:Node` for a computed name on an instance of `Node`, `unknown:<attr>` for a write
/// of `<attr>` on an object of unknown class, `unknown:*` for a computed name on one, and
/// `class:Node` / `class:*` for a computed name on the class object of `Node` / of a class heki
/// cannot name.
fn reported(diags: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let function = message.split('`').nth(1).unwrap_or_default().to_owned();
            let kind = if let Some(rest) = message.split("writes `Node.").nth(1) {
                format!("write:{}", rest.split('`').next().unwrap())
            } else if message.contains("named at run time on an instance of `pkg.model.Node`") {
                "unknown:Node".to_owned()
            } else if message.contains("named at run time on an object of unknown class") {
                "unknown:*".to_owned()
            } else if message.contains("named at run time on the class object `pkg.model.Node`") {
                "class:Node".to_owned()
            } else if message.contains("named at run time on a class object of unknown class") {
                "class:*".to_owned()
            } else if let Some(rest) = message.split("writes `").nth(1) {
                assert!(
                    message.contains("on an object of unknown class"),
                    "{message}"
                );
                format!("unknown:{}", rest.split('`').next().unwrap())
            } else {
                panic!("{message}");
            };
            (function, kind)
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The `(function, kind)` each `# <kind> ...` comment of `source` names, and none else.
fn expected(source: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in source.lines() {
        if let Some(rest) = line.strip_prefix("def ") {
            current = rest.split('(').next().unwrap().to_owned();
        }
        if let Some((_, kinds)) = line.split_once("  # ") {
            for kind in kinds.split(' ') {
                out.push((current.clone(), kind.to_owned()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn computed_names_take_the_constants_the_calls_pass_and_the_class_of_self() {
    let p = Project::new("computed_name_writes");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/m.py", USE);
    let diags = diagnostics(&p);
    assert_eq!(reported(&diags), expected(USE), "{diags:#?}");
}

/// Without `unresolved = "report"`, a name the calls pass on an object of unknown class is
/// no report, and the same name on `self` stays a write of the class attribute.
#[test]
fn names_on_objects_of_unknown_class_need_unresolved_report() {
    let p = Project::new("computed_name_writes_unresolved_ignored");
    let use_ = "from pkg.model import Node, put_raw\n\n\ndef f01(thing, node: Node) -> None:\n    put_raw(thing, \"flag\", 1)\n    node.put(\"flag\", 1)  # write:flag\n";
    let config = CONFIG.replace("unresolved = \"report\"\n", "");
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/m.py", use_);
    let diags = diagnostics(&p);
    assert_eq!(reported(&diags), expected(use_), "{diags:#?}");
}

/// A name computed at run time on a class object sets an attribute of the class, so it writes
/// none that only instances hold: with the boundary forbidding only those (`Node._seen`,
/// `Node._kept`), it is no report, while `Node.flag`, which the class body binds, is one.
#[test]
fn class_objects_hold_no_attribute_only_instances_hold() {
    let p = Project::new("computed_name_writes_class_objects");
    let use_ = "from pkg.model import Node, put_class


def f01(key: str) -> None:
    Node.configure(key, 1)
    put_class(Node, key, 1)
";
    let config = CONFIG.replace("\"Node.flag\", ", "");
    assert_ne!(config, CONFIG);
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/m.py", use_);
    let diags = diagnostics(&p);
    assert_eq!(reported(&diags), expected(use_), "{diags:#?}");
}

/// Writes on modules taken from `sys.modules` under names heki reads: values of
/// `sys.modules` are `ModuleType`, which no project class is.
const MODULE_WRITES: &str = r#"import sys
from typing import Literal


def f01_constant_on_a_module_from_get(name: str) -> None:
    if (module := sys.modules.get(name)) is not None:
        setattr(module, "flag", None)


def f02_literal_on_a_module_from_get(name: str, child: Literal["flag", "_seen"]) -> None:
    if (module := sys.modules.get(name)) is not None:
        setattr(module, child, None)


def f03_store_on_an_indexed_module(name: str) -> None:
    sys.modules[name].flag = None


def f04_constant_on_an_object_of_unknown_class(thing: object) -> None:
    setattr(thing, "flag", None)  # unknown:flag
"#;

/// A store under a name heki cannot read on a module from `sys.modules` (the issue's shape)
/// writes a variable of some module. Only a store by name rebinds a variable of a library
/// module (the next input), so the modules read from `sys.modules` stay modules, and neither
/// store reaches an attribute of a project class.
const MODULE_WRITES_UNKNOWN_NAME: &str = r#"import sys


def f01_constant_on_a_module_from_get(name: str) -> None:
    if (module := sys.modules.get(name)) is not None:
        setattr(module, "flag", None)


def f03_name_unknown(name: str, child: str) -> None:
    if (module := sys.modules.get(name)) is not None:
        setattr(module, child, None)
"#;

/// A store of `modules` on a module may rebind `sys.modules` itself.
const MODULE_WRITES_OF_MODULES: &str = r#"import sys


def f01_constant_on_a_module_from_get(name: str) -> None:
    if (module := sys.modules.get(name)) is not None:
        setattr(module, "flag", None)  # unknown:flag


def f02_rebinds_modules(name: str, child: object) -> None:
    setattr(sys.modules[name], "modules", child)
"#;

#[test]
fn modules_from_sys_modules_hold_no_project_attribute() {
    for (i, source) in [
        MODULE_WRITES,
        MODULE_WRITES_UNKNOWN_NAME,
        MODULE_WRITES_OF_MODULES,
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("module_writes_{i}"));
        p.write("pyproject.toml", CONFIG)
            .write("pkg/__init__.py", "")
            .write("pkg/model.py", "class Node:\n    flag: bool = False\n")
            .write("pkg/m.py", source);
        let diags = diagnostics(&p);
        assert_eq!(reported(&diags), expected(source), "{i}: {diags:#?}");
    }
}

const OWNERS: &str = r#"[project]
name = "t"
version = "0"
dependencies = ["pytest", "pytest-mock"]

[[tool.heki.write-owners]]
name = "api"
targets = ["pkg.api.Client.send"]
allowed-writers = ["pkg.*"]
"#;

const API: &str = "class Client:\n    def send(self) -> None:\n        return None\n";

const SETUP: &str = r#"from pkg.api import Client


def install(f) -> None:
    Client.send = f
"#;

const TESTS: &str = r#"import pkg.api
from pkg.api import Client


def fake(self) -> None:
    return None


def test_assign():
    Client.send = fake  # MUT201


def test_setattr():
    setattr(Client, "send", fake)  # MUT201


def test_patch(mocker):
    mocker.patch.object(Client, "send")  # MUT201


def test_del():
    del Client.send  # MUT201


def test_delattr():
    delattr(Client, "send")  # MUT201


def test_through_the_module():
    pkg.api.Client.send = fake  # MUT201


def test_through_a_local():
    cls = Client
    cls.send = fake  # MUT201


def test_another_attribute():
    Client.other = fake


def test_an_instance_it_makes():
    Client().send = fake
"#;

#[test]
fn stores_through_a_project_class_object_are_write_owner_sites() {
    let p = Project::new("class_object_write_owners");
    p.write("pyproject.toml", OWNERS)
        .write("pkg/__init__.py", "")
        .write("pkg/api.py", API)
        .write("pkg/setup.py", SETUP)
        .write("tests/__init__.py", "")
        .write("tests/test_a.py", TESTS);
    let found: Vec<(String, String)> = (diagnostics(&p).iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(
                message.contains("writes `pkg.api.Client.send`"),
                "{message}"
            );
            let function = message.split('`').nth(1).unwrap().to_owned();
            (function, d["rule_code"].as_str().unwrap().to_owned())
        })
        .collect();
    let mut wanted = Vec::new();
    let mut current = String::new();
    for line in TESTS.lines() {
        if let Some(rest) = line.strip_prefix("def ") {
            current = rest.split('(').next().unwrap().to_owned();
        }
        if let Some((_, code)) = line.split_once("  # ") {
            wanted.push((current.clone(), code.to_owned()));
        }
    }
    let mut found = found;
    found.sort();
    wanted.sort();
    assert_eq!(found, wanted);
}

const REGISTRY_OWNERS: &str = r#"[project]
name = "t"
version = "0"

[tool.heki.lint]
select = ["MUT201", "EFF201"]

[[tool.heki.write-owners]]
name = "registry"
targets = ["pkg.reg.Registry.ITEMS", "pkg.reg.Registry.TABLE", 'pkg.reg.Registry.SLOTS["k"]']
allowed-writers = ["pkg.reg.Registry.reset"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["tests.test_pure"]
forbid-writes = ["pkg.reg.Registry.ITEMS"]
"#;

const REG: &str = r#"class Registry:
    ITEMS: list[str] = []
    TABLE: dict[str, list[str]] = {}
    SLOTS: dict[str, list[str]] = {}

    @classmethod
    def reset(cls) -> None:
        Registry.ITEMS.clear()
"#;

const REGISTRY_TESTS: &str = r#"import pkg.reg
from pkg.reg import Registry


def test_changes(x):
    Registry.ITEMS.append(x)  # ITEMS in place
    pkg.reg.Registry.ITEMS.extend([x])  # ITEMS in place
    Registry.TABLE["k"] = []  # TABLE in place
    del Registry.TABLE["k"]  # TABLE in place
    Registry.TABLE.update(k=[])  # TABLE in place
    Registry.ITEMS += [x]  # ITEMS by attribute
    Registry.SLOTS["k"].append(x)  # SLOTS in place inside an item
    Registry.SLOTS["j"].append(x)
    Registry.SLOTS["k"] = []  # SLOTS in place
    del Registry.SLOTS["j"]


def test_aliases(x):
    cls = Registry
    cls.ITEMS.append(x)  # ITEMS in place
    items = Registry.ITEMS
    items.append(x)  # ITEMS in place


def test_closures(x, name, c):
    if c:
        t = Registry.TABLE["k"]
    else:
        t = Registry.TABLE["j"]
    s = Registry.SLOTS["k"]
    e = Registry.TABLE[name]
    if c:
        both = Registry.ITEMS
    else:
        both = Registry.TABLE

    def add():
        t.append(x)  # TABLE in place inside an item
        s.append(x)  # SLOTS in place inside an item
        s.extend(x)  # SLOTS in place inside an item
        e.append(x)  # TABLE in place inside an item
        both.append(x)

    add()


def test_reads():
    return len(Registry.ITEMS), Registry.TABLE.get("k")
"#;

/// A change in place of the container a class attribute holds, through the class object, is a
/// write of the class attribute as a store through it is: through the class by name, through
/// the module, a local naming the class, a local alias of the container, and a nested scope
/// reading one, the key of an entry target told as it is for an instance's attribute. A closure
/// cell bound to two containers is no change of either, a read writes nothing, and the
/// contract allows its writer.
#[test]
fn changes_in_place_through_a_project_class_object_are_write_owner_sites() {
    let p = Project::new("class_object_in_place");
    p.write("pyproject.toml", REGISTRY_OWNERS)
        .write("pkg/__init__.py", "")
        .write("pkg/reg.py", REG)
        .write("tests/__init__.py", "")
        .write("tests/test_a.py", REGISTRY_TESTS)
        .write(
            "tests/test_pure.py",
            "from pkg.reg import Registry\n\n\ndef test_pure(x):\n    Registry.ITEMS.append(x)\n",
        );
    let mut found: Vec<(String, u64, String)> = (diagnostics(&p).iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let target = message.split('`').nth(3).unwrap();
            let how = message
                .split_once(" (")
                .unwrap()
                .1
                .split_once(')')
                .unwrap()
                .0;
            let path = d["path"].as_str().unwrap().replace('\\', "/");
            let file = path.rsplit('/').next().unwrap().to_owned();
            let line = d["line"].as_u64().unwrap();
            let rule = d["rule_code"].as_str().unwrap();
            (file, line, format!("{rule} {target} {how}"))
        })
        .collect();
    let mut wanted: Vec<(String, u64, String)> = (REGISTRY_TESTS.lines().zip(1..))
        .filter_map(|(text, line)| {
            let (_, what) = text.split_once("  # ")?;
            let (attr, how) = what.split_once(' ').unwrap();
            let target = format!("pkg.reg.Registry.{attr}");
            let target = match attr {
                "SLOTS" => format!("{target}[\"k\"]"),
                _ => target,
            };
            Some((
                "test_a.py".to_owned(),
                line,
                format!("MUT201 {target} {how}"),
            ))
        })
        .collect();
    for rule in ["EFF201", "MUT201"] {
        let what = format!("{rule} pkg.reg.Registry.ITEMS in place");
        wanted.push(("test_pure.py".to_owned(), 5, what));
    }
    found.sort();
    wanted.sort();
    assert_eq!(found, wanted);
}

const GETTERS: &str = r#"class Node:
    def __init__(self) -> None:
        self.flag = False
        self.plain = 0

    @property
    def touched(self) -> bool:
        self.flag = True
        return self.flag

    @property
    def keeper(self) -> "Keeper":
        return Keeper(self)


class Keeper:
    def __init__(self, node: Node) -> None:
        self.node = node

    def __call__(self) -> None:
        self.node._kept = 1
"#;

const GETTER_READS: &str = r#"from pkg.model import Node

TOUCHED = "touched"


def f01_attribute(node: Node) -> object:
    return node.touched  # write:flag


def f02_getattr(node: Node) -> object:
    return getattr(node, "touched")  # write:flag


def f03_getattr_with_default(node: Node) -> object:
    return getattr(node, "touched", None)  # write:flag


def f04_module_constant(node: Node) -> object:
    return getattr(node, TOUCHED)  # write:flag


def f05_plain_attribute(node: Node) -> object:
    return getattr(node, "plain")


def f06_shadowed(node: Node, getattr) -> object:
    return getattr(node, "touched")


def f07_held(node: Node) -> object:
    held = getattr(node, "touched")  # write:flag
    return held()


def f08_called(node: Node) -> None:
    getattr(node, "keeper")()  # write:_kept


def f09_held_called(node: Node) -> None:
    held = getattr(node, "keeper", None)
    held()  # write:_kept
"#;

/// `getattr(obj, "name")` with a constant name reads the attribute as `obj.name` does, so it
/// runs a property getter and writes what the getter writes. Calling the value runs what the
/// property returns, as `obj.name()` does. A name that is no property, and a name shadowing
/// `getattr`, run none. (Calls heki cannot resolve, of the parameter shadowing
/// `getattr` and of the getter's value, are reported only under `unresolved = "report"`.)
#[test]
fn getattr_with_a_constant_name_runs_the_property_getter() {
    let p = Project::new("computed_name_writes_getattr_getters");
    let config = CONFIG.replace("unresolved = \"report\"\n", "");
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", GETTERS)
        .write("pkg/m.py", GETTER_READS);
    let diags = diagnostics(&p);
    assert_eq!(reported(&diags), expected(GETTER_READS), "{diags:#?}");
}
