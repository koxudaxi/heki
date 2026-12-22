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
    put_class(Node, "flag", 1)  # unknown:flag


def f21_class_object_run_time_name(key: str) -> None:
    put_class(Node, key, 1)  # unknown:*


def f22_built_name_no_target_has(thing: object, node: Node, kind: str) -> None:
    setattr(thing, f"visit_{kind}", 1)
    setattr(node, f"visit_{kind}", 1)


def f23_built_name_of_a_target(thing: object, kind: str) -> None:
    setattr(thing, f"fl{kind}", 1)  # unknown:*


def f24_built_name_of_a_target_on_its_class(node: Node, kind: str) -> None:
    setattr(node, f"{kind}seen", 1)  # unknown:Node
"#;

fn diagnostics(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(function, kind)` of every report: `write:<attr>` for a write of `Node.<attr>`,
/// `unknown:Node` for a computed name on `Node` or an instance of it, `unknown:<attr>` for a
/// write of `<attr>` on an object of unknown class, and `unknown:*` for a computed name on one.
fn reported(diags: &[Value]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let function = message.split('`').nth(1).unwrap_or_default().to_owned();
            let kind = if let Some(rest) = message.split("writes `Node.").nth(1) {
                format!("write:{}", rest.split('`').next().unwrap())
            } else if message.contains("named at run time on `pkg.model.Node`") {
                "unknown:Node".to_owned()
            } else if message.contains("named at run time on an object of unknown class") {
                "unknown:*".to_owned()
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

const CLASS_OBJECT_USE: &str = r#"from pkg.model import Node


class Plain:
    pass


def put(kind: type[Node], key: str, value: object) -> None:
    setattr(kind, key, value)


def f01_run_time_name(key: str) -> None:
    setattr(Node, key, 1)  # unknown:Node


def f02_constants_handed_to_the_write() -> None:
    put(Node, "flag", 1)  # write:flag
    put(Node, "_other", 1)


def f03_name_of_the_scope_function(key: str) -> None:
    put(Node, key, 1)  # unknown:Node


def f04_name_no_target_fits(kind: str) -> None:
    setattr(Node, f"visit_{kind}", 1)


def f05_one_of_two_classes(plain: bool, key: str) -> None:
    kind = dict if plain else Node
    setattr(kind, key, 1)


def put_on_type(node: Node, key: str, value: object) -> None:
    setattr(type(node), key, value)


def f06_constants_handed_on_with_an_instance(node: Node) -> None:
    put_on_type(node, "flag", 1)  # write:flag
    put_on_type(node, "_other", 1)


def f07_another_constant_handed_on_with_an_instance(node: Node) -> None:
    put_on_type(node, "_other", 1)


def put_on_type_of_either(value: Node | Plain, key: str) -> None:
    setattr(type(value), key, 1)


def f08_names_handed_on_with_either(node: Node, plain: Plain) -> None:
    put_on_type_of_either(node, "_other")
    put_on_type_of_either(plain, "flag")


def f09_namespace_that_takes_no_store(key: str) -> None:
    vars(Node)[key] = 1
    del Node.__dict__[key]
"#;

/// A name computed at run time on the class object of `Node` may be any target on `Node`, and a
/// constant the calls pass for the name is that attribute alone. An object that may be the class
/// object of one of several classes gives no report, and a class's namespace takes no store.
#[test]
fn a_boundary_judges_run_time_names_on_a_class_object() {
    let p = Project::new("computed_name_writes_class_object");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/m.py", CLASS_OBJECT_USE);
    let diags = diagnostics(&p);
    assert_eq!(reported(&diags), expected(CLASS_OBJECT_USE), "{diags:#?}");
}

/// Writes on class objects, each under the constant name ATTR (`<object>_constant`) and under a
/// name computed at run time (`<object>_computed`).
const CLASS_OBJECT_PAIRS: &str = r#"class Base:
    mode = 0
    level = 0
    limit: int


class Parser(Base):
    mode = 1
    limit: int

    def __init__(self) -> None:
        self.level = 1

    @classmethod
    def method_constant(cls) -> None:
        cls.ATTR = 1

    @classmethod
    def method_computed(cls, key: str) -> None:
        setattr(cls, key, 1)


class Sub(Parser):
    pass


def named_constant() -> None:
    Parser.ATTR = 1


def named_computed(key: str) -> None:
    setattr(Parser, key, 1)


def annotated_constant(kind: type[Parser]) -> None:
    kind.ATTR = 1


def annotated_computed(kind: type[Parser], key: str) -> None:
    setattr(kind, key, 1)


def type_of_constant(parser: Parser) -> None:
    del type(parser).ATTR


def type_of_computed(parser: Parser, key: str) -> None:
    delattr(type(parser), key)


def subclass_constant() -> None:
    Sub.ATTR = 1


def subclass_computed(key: str) -> None:
    setattr(Sub, key, 1)


def either_constant(flag: bool) -> None:
    kind = Sub if flag else Base
    kind.ATTR = 1


def either_computed(flag: bool, key: str) -> None:
    setattr(Sub if flag else Base, key, 1)


def type_of_either_constant(value: Parser | Base) -> None:
    type(value).ATTR = 1


def type_of_either_computed(value: Parser | Base, key: str) -> None:
    setattr(type(value), key, 1)


def base_constant() -> None:
    Base.ATTR = 1


def base_computed(key: str) -> None:
    setattr(Base, key, 1)
"#;

/// A name computed at run time on a class object is judged as the target's own name written
/// there, whether the class body binds the target (`mode`), only `__init__` sets it (`level`) or
/// an annotation alone declares it (`limit`). The class above the target's is none of its
/// classes, and one of several classes is reported under neither name.
#[test]
fn a_run_time_name_on_a_class_object_is_judged_as_the_name_of_the_target() {
    for attr in ["mode", "level", "limit"] {
        let p = Project::new(&format!("computed_name_writes_class_pairs_{attr}"));
        let config = format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT205\", \"EFF201\"]\n\n[[tool.heki.write-owners]]\nname = \"parser\"\ntargets = [\"m.Parser.{attr}\"]\nallowed-writers = [\"m.Parser.__init__\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"m\"]\nforbid-writes = [\"m.Parser.{attr}\"]\nunresolved = \"report\"\n"
        );
        p.write("pyproject.toml", &config)
            .write("m.py", &CLASS_OBJECT_PAIRS.replace("ATTR", attr));
        let diags = diagnostics(&p);
        let reported = |rule: &str, suffix: &str| -> Vec<&str> {
            let mut objects: Vec<_> = (diags.iter())
                .filter(|d| d["rule_code"] == rule)
                .filter_map(|d| d["qualname"].as_str().unwrap().strip_suffix(suffix))
                .collect();
            objects.sort_unstable();
            objects
        };
        for (rule, suffix) in [
            ("MUT201", "_constant"),
            ("EFF201", "_constant"),
            ("MUT205", "_computed"),
            ("EFF201", "_computed"),
        ] {
            assert_eq!(
                reported(rule, suffix),
                ["Parser.method", "annotated", "named", "subclass", "type_of"],
                "{attr} {rule} {suffix}: {diags:#?}"
            );
        }
    }
}

/// The writes of [`CLASS_OBJECT_PAIRS`]'s kinds as code makes them, with the default mode of an
/// owner contract.
const CONFIGURED_PARSER: &str = r#"class Parser:
    mode = "strict"

    @classmethod
    def configure(cls, name, value):
        setattr(cls, name, value)  # reported


def allowed():
    pass


def by_class(name, value):
    setattr(Parser, name, value)  # reported


def by_type(cls: type[Parser], name, value):
    setattr(cls, name, value)  # reported


def direct(value):
    Parser.mode = value  # reported
"#;

/// Without type annotations on the names and values, every write of the class attribute is
/// reported, by its name and under a computed one.
#[test]
fn functions_configuring_a_class_are_reported() {
    let p = Project::new("computed_name_writes_configured");
    p.write("heki.toml", "[[write-owners]]\nname = \"mode\"\ntargets = [\"pkg.parser.Parser.mode\"]\nallowed-writers = [\"pkg.parser.allowed\"]\nunresolved = \"unique\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/parser.py", CONFIGURED_PARSER);
    let diags = diagnostics(&p);
    let found: Vec<_> = (diags.iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (6, "MUT205"),
            (14, "MUT205"),
            (18, "MUT205"),
            (22, "MUT201")
        ],
        "{diags:#?}"
    );
}

/// A helper writing a computed name on an instance and on its class makes one report of two
/// sites, so a baseline recording the write on the instance does not take the one on the class.
#[test]
fn a_baseline_counts_run_time_names_on_an_instance_and_on_its_class() {
    let p = Project::new("computed_name_writes_class_baseline");
    let helper = "from pkg.model import Node\n\n\ndef put(node: Node, key: str) -> None:\n    setattr(node, key, 1)\n";
    let baseline = ["--baseline", "heki-baseline.toml"];
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/put.py", helper)
        .write(
            "pkg/m.py",
            "from pkg.model import Node\nfrom pkg.put import put\n\n\ndef f(node: Node, key: str) -> None:\n    put(node, key)\n",
        );
    assert_eq!(
        p.check(&[baseline[0], baseline[1], "--update-baseline"]).0,
        0
    );
    assert_eq!(p.check(&baseline).0, 0);
    p.write(
        "pkg/put.py",
        &format!("{helper}    setattr(Node, key, 1)\n"),
    );
    let (code, stdout, stderr) = p.check(&baseline);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stderr.contains("allows 1 site(s), found 2"), "{stderr}");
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

/// The contracts [`BUILT_WRITES`] names, each with its target.
const BUILT_TARGETS: [(&str, &str); 4] = [
    ("results", "pkg.parser.Parser.results"),
    ("seen", "pkg.parser.Parser.__seen"),
    ("caches", "pkg.parser.Parser._*_cache"),
    ("limit", "pkg.api.LIMIT"),
];

const BUILT_PARSER: &str = r#"class Parser:
    def __init__(self) -> None:
        self.results: list[str] = []
        self.__seen: set[str] = set()
        self._node_cache: dict[str, str] = {}

    def seen(self) -> set[str]:
        return self.__seen
"#;

/// Each row names the contracts that report it: the text heki reads at the ends of the name
/// fits a name their target has.
const BUILT_WRITES: &str = r#"from unittest import mock

import pkg.api
from pkg.parser import Parser


def other_head(obj: object, kind: str) -> None:
    setattr(obj, f"visit_{kind}", 1)


def other_head_on_the_class(parser: Parser, kind: str) -> None:
    setattr(parser, f"visit_{kind}", 1)


def head(obj: object, kind: str) -> None:
    setattr(obj, f"res{kind}", 1)  # results


def head_on_the_class(parser: Parser, kind: str) -> None:
    setattr(parser, f"res{kind}", 1)  # results


def other_tail(obj: object, kind: str) -> None:
    setattr(obj, kind + "_text", 1)


def tail(obj: object, kind: str) -> None:
    setattr(obj, kind + "sults", 1)  # results


def ends_longer_than_the_name(obj: object, kind: str) -> None:
    setattr(obj, f"resul{kind}ults", 1)


def both_ends(obj: object, kind: str) -> None:
    setattr(obj, "re%sts" % kind, 1)  # results


def no_constant_end(obj: object, kind: str, name: str) -> None:
    setattr(obj, f"{kind}_{name}", 1)  # results seen caches limit


def private(obj: object, kind: str) -> None:
    setattr(obj, f"_Parser__{kind}", 1)  # seen caches


def private_of_another_class(obj: object, kind: str) -> None:
    setattr(obj, f"_Lexer__{kind}n", 1)


def glob(obj: object, kind: str) -> None:
    setattr(obj, f"_{kind}_cache", 1)  # caches


def glob_tail(obj: object, kind: str) -> None:
    setattr(obj, f"{kind}he", 1)  # caches


def deleted(obj: object, kind: str) -> None:
    delattr(obj, f"visit_{kind}")


def deleted_target(obj: object, kind: str) -> None:
    delattr(obj, f"res{kind}")  # results


def past_the_class(obj: object, kind: str) -> None:
    object.__setattr__(obj, f"visit_{kind}", 1)


def past_the_class_target(obj: object, kind: str) -> None:
    object.__setattr__(obj, f"res{kind}", 1)  # results


def by_dict(parser: Parser, kind: str) -> None:
    parser.__dict__[f"visit_{kind}"] = 1


def by_dict_target(parser: Parser, kind: str) -> None:
    parser.__dict__[f"res{kind}"] = 1  # results


def patched(kind: str) -> None:
    mock.patch.object(Parser, f"visit_{kind}", 1).start()


def patched_target(kind: str) -> None:
    mock.patch.object(Parser, f"res{kind}", 1).start()  # results


def in_a_module(kind: str) -> None:
    setattr(pkg.api, f"VISIT_{kind}", 1)


def in_a_module_target(kind: str) -> None:
    setattr(pkg.api, f"LIM{kind}", 1)  # limit


def two_writes(obj: object, kind: str) -> None:
    setattr(obj, f"res{kind}", 1)  # results
    setattr(obj, f"LIM{kind}", 1)  # limit
"#;

/// A name built at run time is a write of the targets its constant text fits only, on an object
/// of unknown class, on an instance of the class, and in a module's namespace. Each contract is
/// checked alone: a site several contracts report is one report, which names the first.
#[test]
fn a_name_built_at_run_time_is_one_its_constant_text_fits() {
    for (name, target) in BUILT_TARGETS {
        let files = [
            ("pkg/api.py", "LIMIT = 1\n"),
            ("pkg/parser.py", BUILT_PARSER),
            ("pkg/m.py", BUILT_WRITES),
        ];
        assert_reported_lines(("built", name, target), &files, |text| {
            (text.split_once("  # ")).is_some_and(|(_, names)| names.split(' ').any(|n| n == name))
        });
    }
}

/// `MUT205` of one contract on `target`, whose writers are all outside `pkg.parser`, reports the
/// lines of the last of `files` that `reports` says, and no other.
fn assert_reported_lines(
    (group, name, target): (&str, &str, &str),
    files: &[(&str, &str)],
    reports: impl Fn(&str) -> bool,
) {
    let p = Project::new(&format!("computed_name_writes_{group}_{name}"));
    let config = format!(
        "[project]\nname = \"t\"\nversion = \"0\"\n\n[tool.heki.lint]\nselect = [\"MUT205\"]\n\n[[tool.heki.write-owners]]\nname = \"{name}\"\ntargets = [\"{target}\"]\nallowed-writers = [\"pkg.parser.*\"]\n"
    );
    p.write("pyproject.toml", &config)
        .write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    let diags = diagnostics(&p);
    let mut found: Vec<u64> = (diags.iter().map(|d| d["line"].as_u64().unwrap())).collect();
    found.sort_unstable();
    let (_, writes) = files.last().unwrap();
    let wanted: Vec<u64> = (1..)
        .zip(writes.lines())
        .filter_map(|(line, text)| reports(text).then_some(line))
        .collect();
    assert_eq!(found, wanted, "{name}: {diags:#?}");
}

/// Attributes of [`LISTED_PARSER`], each with whether it may hold a function: a write of a name
/// taken from the functions an object has is one of those only.
const LISTED_TARGETS: [(&str, &str, bool); 29] = [
    ("declared", "pkg.parser.Parser.results", false),
    ("private", "pkg.parser.Parser.__seen", false),
    ("optional", "pkg.parser.Parser.limit", false),
    ("project_class", "pkg.parser.Parser.node", false),
    ("library_class", "pkg.parser.Parser.pattern", false),
    ("library_class_of_an_abc", "pkg.parser.Parser.path", true),
    ("property", "pkg.parser.Parser.shown", true),
    ("method", "pkg.parser.Parser.parse", true),
    ("method_of_a_base", "pkg.parser.Parser.close", true),
    ("method_of_a_subclass", "pkg.parser.Parser.title", true),
    ("callable", "pkg.parser.Parser.handler", true),
    ("function_type", "pkg.parser.Parser.plain", true),
    ("method_type", "pkg.parser.Parser.bound", true),
    ("hashable", "pkg.parser.Parser.key", true),
    ("any", "pkg.parser.Parser.anything", true),
    ("object", "pkg.parser.Parser.thing", true),
    ("union_with_callable", "pkg.parser.Parser.either", true),
    ("union_with_any", "pkg.parser.Parser.loose", true),
    ("protocol", "pkg.parser.Parser.proto", true),
    ("abstract", "pkg.parser.Parser.backend", true),
    ("subclass_hook", "pkg.parser.Parser.hooked", true),
    ("without_annotation", "pkg.parser.Parser.count", true),
    ("stored_function", "pkg.parser.Parser.lazy", true),
    ("untyped", "pkg.parser.Parser.untyped", true),
    ("undeclared", "pkg.parser.Parser.missing", true),
    ("set_on_the_class", "pkg.parser.Parser.installed", true),
    ("set_on_a_class_object", "pkg.parser.Parser.narrowed", true),
    ("descriptor", "pkg.parser.Parser.default", true),
    ("glob", "pkg.parser.Parser.*", true),
];

const LISTED_PARSER: &str = r#"import abc
import pathlib
import re
import types
from collections.abc import Callable, Hashable
from typing import Any, Protocol


class Node:
    pass


class CalledNode(Node):
    def __call__(self) -> int:
        return 1


class Runs(Protocol):
    def __call__(self) -> int: ...


class Backend(abc.ABC):
    pass


class Hooked(metaclass=abc.ABCMeta):
    @classmethod
    def __subclasshook__(cls, other: type) -> bool:
        return hasattr(other, "__call__")


class Default:
    def __get__(self, obj: object, owner: type | None = None) -> object:
        return self if obj is None else 7


class Base:
    def close(self) -> None:
        pass


class Parser(Base):
    close: int
    title: str
    installed: str
    narrowed: str
    default: int = Default()

    def __init__(self, node: Node, path: pathlib.Path, handler: Callable[[], None]) -> None:
        self.results: list[str] = []
        self.__seen: set[str] = set()
        self.limit: int | None = None
        self.count = 0
        self.node: Node = node
        self.path: pathlib.Path = path
        self.pattern: re.Pattern[str] = re.compile("")
        self.handler: Callable[[], None] = handler

    def fill(self, plain: types.FunctionType, bound: types.MethodType, key: Hashable) -> None:
        self.plain: types.FunctionType = plain
        self.bound: types.MethodType = bound
        self.key: Hashable = key

    def load(self, anything: Any, thing: object, untyped, proto: Runs) -> None:
        self.anything: Any = anything
        self.thing: object = thing
        self.untyped = untyped
        self.proto: Runs = proto

    def choose(self, backend: Backend, hooked: Hooked, lazy: bool) -> None:
        self.either: int | Callable[[], int] = 1
        self.loose: int | Any = 1
        self.backend: Backend = backend
        self.hooked: Hooked = hooked
        if lazy:
            self.lazy = lambda: 1
        else:
            self.lazy = 1

    @property
    def shown(self) -> str:
        return ""

    def parse(self) -> None:
        self.results.append("x")

    def seen(self) -> set[str]:
        return self.__seen


class Loud(Parser):
    def title(self) -> str:
        return "loud"


def install() -> None:
    Parser.installed = lambda self: "installed"


def narrow(obj: object) -> None:
    if isinstance(obj, type):
        obj.narrowed = lambda self: "narrowed"
"#;

/// Each `# listed` row writes a name taken from the functions the object itself has, each `# any`
/// row a name that may be any other.
const LISTED_WRITES: &str = r#"import inspect
from inspect import getmembers, isfunction
from typing import TypeVar
from unittest import mock

from pkg.parser import Parser

T = TypeVar("T")


def by_keyword(cls: type[T]) -> type[T]:
    for name, method in inspect.getmembers(cls, predicate=inspect.isfunction):
        setattr(cls, name, method)  # listed
    return cls


def by_position(cls):
    for name, method in getmembers(cls, isfunction):
        setattr(cls, name, method)  # listed
    return cls


def bare_type(cls: type) -> type:
    for name, method in inspect.getmembers(cls, inspect.isbuiltin):
        setattr(cls, name, method)  # listed
    return cls


def bound_methods(obj: object) -> None:
    for name, method in inspect.getmembers(obj, inspect.ismethod):
        setattr(obj, name, method)  # listed


def on_the_class(parser: Parser) -> None:
    for name, method in inspect.getmembers(parser, inspect.ismethod):
        setattr(parser, name, method)  # listed


def held(cls) -> None:
    pairs = inspect.getmembers(cls, inspect.isfunction)
    for name, method in pairs:
        setattr(cls, name, method)  # listed


def sorted_copy(cls) -> None:
    for name, method in sorted(inspect.getmembers(cls, inspect.isfunction)):
        setattr(cls, name, method)  # listed


def copied_receiver(cls) -> None:
    same = cls
    for name, method in inspect.getmembers(same, inspect.isfunction):
        setattr(cls, name, method)  # listed


def deleted(obj: object) -> None:
    for name, method in inspect.getmembers(obj, inspect.isfunction):
        delattr(obj, name)  # listed


def past_the_class(obj: object) -> None:
    for name, method in inspect.getmembers(obj, inspect.ismethod):
        object.__setattr__(obj, name, method)  # listed


def by_dict(parser: Parser) -> None:
    for name, method in inspect.getmembers(parser, inspect.ismethod):
        parser.__dict__[name] = method  # listed


def of_the_class_by_name() -> None:
    for name, method in inspect.getmembers(Parser, inspect.isfunction):
        setattr(Parser, name, method)  # listed


def patched(cls: type[T]) -> None:
    for name, method in inspect.getmembers(cls, inspect.isfunction):
        mock.patch.object(cls, name, method).start()  # listed


def nested(flag: bool):
    def inner(cls: type[T]) -> type[T]:
        for name, method in inspect.getmembers(cls, inspect.isfunction):
            setattr(cls, name, method)  # listed
        return cls

    return inner


def listed_outside(cls):
    pairs = inspect.getmembers(cls, inspect.isfunction)

    def inner() -> None:
        for name, method in pairs:
            setattr(cls, name, method)  # any

    return inner


def every_member(cls) -> None:
    for name, method in inspect.getmembers(cls):
        setattr(cls, name, method)  # any


def no_test(cls) -> None:
    for name, method in inspect.getmembers(cls, None):
        setattr(cls, name, method)  # any


def own_test(cls) -> None:
    for name, method in inspect.getmembers(cls, lambda v: callable(v)):
        setattr(cls, name, method)  # any


def routines(cls) -> None:
    for name, method in inspect.getmembers(cls, inspect.isroutine):
        setattr(cls, name, method)  # any


def descriptors(cls) -> None:
    for name, method in inspect.getmembers(cls, predicate=inspect.ismethoddescriptor):
        setattr(cls, name, method)  # any


def test_of_one_branch(cls, only: bool) -> None:
    test = inspect.isfunction if only else None
    for name, method in inspect.getmembers(cls, test):
        setattr(cls, name, method)  # any


def test_of_the_outer_function(only: bool):
    test = inspect.isfunction if only else None

    def inner(cls) -> None:
        for name, method in inspect.getmembers(cls, test):
            setattr(cls, name, method)  # any

    return inner


def test_in_a_local(cls) -> None:
    test = inspect.isfunction
    for name, method in inspect.getmembers(cls, test):
        setattr(cls, name, method)  # listed


def unpacked_arguments(cls, options: dict) -> None:
    for name, method in inspect.getmembers(cls, **options):
        setattr(cls, name, method)  # any


def of_another_object(cls, source) -> None:
    for name, method in inspect.getmembers(source, inspect.isfunction):
        setattr(cls, name, method)  # any


def renamed(cls) -> None:
    for name, method in inspect.getmembers(cls, inspect.isfunction):
        name = name.removeprefix("default_")
        setattr(cls, name, method)  # any


def other_receiver(cls, other) -> None:
    for name, method in inspect.getmembers(cls, inspect.isfunction):
        cls = other
        setattr(cls, name, method)  # any


def extended(cls) -> None:
    pairs = inspect.getmembers(cls, inspect.isfunction)
    pairs.extend([("results", len)])
    for name, method in pairs:
        setattr(cls, name, method)  # any


def handed_on(cls, change) -> None:
    pairs = inspect.getmembers(cls, inspect.isfunction)
    change(pairs)
    for name, method in pairs:
        setattr(cls, name, method)  # any


def listed_then_given(obj, updates: dict) -> None:
    for name, method in inspect.getmembers(obj, inspect.ismethod):
        setattr(obj, name, method)  # listed
    for name, value in updates.items():
        setattr(obj, name, value)  # any


def given_then_listed(obj, updates: dict) -> None:
    for name, value in updates.items():
        setattr(obj, name, value)  # any
    for name, method in inspect.getmembers(obj, inspect.ismethod):
        setattr(obj, name, method)  # listed
"#;

/// A name taken from the functions an object has (`inspect.getmembers(cls, inspect.isfunction)`)
/// and written back on that object is a write of the targets only that may hold a function.
#[test]
fn a_name_of_a_function_the_object_has_is_one_a_function_may_be_held_under() {
    for (name, target, holds_function) in LISTED_TARGETS {
        let files = [
            ("pkg/parser.py", LISTED_PARSER),
            ("pkg/m.py", LISTED_WRITES),
        ];
        assert_reported_lines(("listed", name, target), &files, |text| {
            text.ends_with("  # any") || holds_function && text.ends_with("  # listed")
        });
    }
}

/// Class decorators and a helper that write each function of the class they get back on it.
const TRACING: &str = r#"import inspect
from typing import TypeVar

T = TypeVar("T")


def wrap(f):
    return f


def typed(cls: type[T]) -> type[T]:
    for name, method in inspect.getmembers(cls, predicate=inspect.isfunction):
        setattr(cls, name, method)  # listed
    return cls


def bare(cls):
    for name, method in inspect.getmembers(cls, inspect.isfunction):
        setattr(cls, name, wrap(method))  # listed
    return cls


def bare_type(cls: type):
    for name, method in inspect.getmembers(cls, inspect.isfunction):
        setattr(cls, name, method)  # listed
    return cls


def flagged(flag: bool):
    def inner(cls: type[T]) -> type[T]:
        for name, method in inspect.getmembers(cls, inspect.isfunction):
            setattr(cls, name, method)  # listed
        return cls

    return inner


def called(cls, flag: bool) -> None:
    for name, method in inspect.getmembers(cls, inspect.isfunction):
        setattr(cls, name, method)  # listed
"#;

/// The writes of [`LISTED_WRITES`] get no class from any call. Here the class of the target is
/// handed to them, so each write is also a store on that class: it puts a function under no name
/// that holds none, as a store under any name the call gives may.
#[test]
fn a_function_written_back_on_the_class_that_has_it_makes_no_other_attribute_hold_one() {
    let parser = "from pkg.m import bare, bare_type, called, flagged, typed\n\n\n@typed\n@bare\n@bare_type\n@flagged(True)\nclass Parser:\n    def __init__(self) -> None:\n        self.results: list[str] = []\n\n    def parse(self) -> None:\n        self.results.append(\"x\")\n\n\ncalled(Parser, True)\n";
    let by_name = "import inspect\n\nfrom pkg.parser import Parser\n\nfor name, method in inspect.getmembers(Parser, inspect.isfunction):\n    setattr(Parser, name, method)\n";
    let given = "from pkg.parser import Parser\n\n\ndef put(cls, name, f) -> None:\n    setattr(cls, name, f)\n\n\nput(Parser, input(), print)\n";
    let given_by_name = "from pkg.parser import Parser\n\nsetattr(Parser, input(), print)\n";
    for (name, attr, other, reported) in [
        ("handed", "results", "", false),
        ("by_name", "results", by_name, false),
        ("method", "parse", "", true),
        ("given", "results", given, true),
        ("given_by_name", "results", given_by_name, true),
    ] {
        let p = Project::new(&format!("computed_name_writes_back_{name}"));
        // The module of the other store may write the target: the rows judge `pkg.m` alone.
        let config = format!(
            "[project]\nname = \"t\"\nversion = \"0\"\n\n[tool.heki.lint]\nselect = [\"MUT205\"]\n\n[[tool.heki.write-owners]]\nname = \"{name}\"\ntargets = [\"pkg.parser.Parser.{attr}\"]\nallowed-writers = [\"pkg.parser.Parser.*\", \"pkg.other\", \"pkg.other.*\"]\n"
        );
        p.write("pyproject.toml", &config)
            .write("pkg/__init__.py", "")
            .write("pkg/m.py", TRACING)
            .write("pkg/parser.py", parser)
            .write("pkg/other.py", other);
        let diags = diagnostics(&p);
        let found: Vec<_> = (diags.iter())
            .map(|d| (d["path"].as_str().unwrap(), d["line"].as_u64().unwrap()))
            .collect();
        let wanted: Vec<_> = (1..)
            .zip(TRACING.lines())
            .filter(|(_, text)| reported && text.ends_with("  # listed"))
            .map(|(line, _)| ("pkg/m.py", line))
            .collect();
        assert_eq!(found, wanted, "{name}: {diags:#?}");
    }
}

const LISTED_USE: &str = r#"import inspect


def f1_functions(obj: object) -> None:
    for name, f in inspect.getmembers(obj, inspect.ismethod):
        setattr(obj, name, f)


def f2_members(obj: object) -> None:
    for name, f in inspect.getmembers(obj):
        setattr(obj, name, f)
"#;

/// An effect boundary judges such a write by its write targets the same way.
#[test]
fn a_boundary_takes_a_name_of_a_function_for_the_targets_that_may_hold_one() {
    let unknown = |functions: &[&str]| -> Vec<(String, String)> {
        (functions.iter())
            .map(|f| ((*f).to_owned(), "unknown:*".to_owned()))
            .collect()
    };
    for (attr, functions) in [
        ("results", &["f2_members"][..]),
        ("count", &["f1_functions", "f2_members"][..]),
        ("handler", &["f1_functions", "f2_members"][..]),
    ] {
        let p = Project::new(&format!("computed_name_writes_boundary_{attr}"));
        let config = CONFIG.replace(
            r#"["Node.flag", "Node._seen", "Node._kept"]"#,
            &format!("[\"pkg.parser.Parser.{attr}\"]"),
        );
        p.write("pyproject.toml", &config)
            .write("pkg/__init__.py", "")
            .write("pkg/parser.py", LISTED_PARSER)
            .write("pkg/m.py", LISTED_USE);
        let diags = diagnostics(&p);
        assert_eq!(reported(&diags), unknown(functions), "{attr}: {diags:#?}");
    }
}

/// The type heki infers for an attribute without an annotation misses a function that allowed
/// code puts on an instance in each of these ways, so only the annotation removes the report.
#[test]
fn an_attribute_without_an_annotation_may_hold_a_function_whatever_the_code_stores() {
    let write = "import inspect\n\n\ndef f(obj):\n    for name, value in inspect.getmembers(obj, inspect.isfunction):\n        delattr(obj, name)  # listed\n";
    for (way, put) in [
        (
            "patch",
            "def put(parser: Parser) -> None:\n    patch.object(parser, NAME, lambda: 2).start()\n",
        ),
        (
            "dict",
            "def put(parser) -> None:\n    parser.__dict__[NAME] = lambda: 2\n",
        ),
        (
            "update",
            "def put(parser, **values) -> None:\n    vars(parser).update(values)\n",
        ),
    ] {
        for (attr, reported) in [("raw", true), ("typed", false)] {
            let parser = format!(
                "from unittest.mock import patch\n\n\nclass Parser:\n    def __init__(self) -> None:\n        self.raw = 1\n        self.typed: int = 1\n\n\n{}",
                put.replace("NAME", &format!("\"{attr}\""))
            );
            let target = format!("pkg.parser.Parser.{attr}");
            assert_reported_lines(
                ("put", &format!("{way}_{attr}"), &target),
                &[("pkg/parser.py", &parser), ("pkg/m.py", write)],
                |text| reported && text.ends_with("  # listed"),
            );
        }
    }
}

/// An annotation names one candidate where the module may bind its name to another class before
/// it counts, and so does the base a class takes it from: the attribute may hold a function,
/// though `partial` is none. A class that is a `Parser` only where its base is one keeps the
/// annotation of `Parser`.
#[test]
fn an_attribute_declared_by_an_import_bound_again_may_hold_a_function() {
    let base = "from functools import partial\n\n\nclass Base:\n    def __init__(self, handler) -> None:\n        self.held: partial = handler\n";
    let write = "import inspect\n\n\ndef f(obj):\n    for name, value in inspect.getmembers(obj, inspect.isfunction):\n        setattr(obj, name, value)  # listed\n";
    let own = "from functools import partial as Handler\n\n{again}\n\nclass Parser:\n    def __init__(self, handler) -> None:\n        self.held: Handler = handler\n";
    let taken =
        "from pkg.base import Base as Handler\n\n{again}\n\nclass Parser(Handler):\n    pass\n";
    let loud = "import importlib\nimport os\n\nfrom pkg.parser import Parser\n\nif os.environ.get(\"HANDLERS\"):\n    Parser = importlib.import_module(os.environ[\"HANDLERS\"]).Parser\n\n\nclass Loud(Parser):\n    pass\n";
    let again = "if os.environ.get(\"HANDLERS\"):\n    Handler = importlib.import_module(os.environ[\"HANDLERS\"]).Handler\n";
    for (name, parser, again, reported) in [
        ("own", own, "", false),
        ("own_bound_again", own, again, true),
        ("taken", taken, "", false),
        ("taken_bound_again", taken, again, true),
        ("declared_in_the_family", own, "", false),
    ] {
        let parser = format!(
            "import importlib\nimport os\n{}",
            parser.replace("{again}", again)
        );
        let loud = match name {
            "declared_in_the_family" => loud,
            _ => "",
        };
        assert_reported_lines(
            ("declared_by", name, "pkg.parser.Parser.held"),
            &[
                ("pkg/base.py", base),
                ("pkg/parser.py", &parser),
                ("pkg/loud.py", loud),
                ("pkg/m.py", write),
            ],
            |text| reported && text.ends_with("  # listed"),
        );
    }
}
