//! `MUT101` (`cached-property-stale-mutation`) and `MUT111` (`cached-property-stale-read`), both
//! opt-in, end to end: their exact claims, one counterexample per premise of those claims, and the shapes of
//! datamodel-code-generator's parsers that the claims must and must not cover.

mod common;

use common::Project;
use serde_json::Value;

/// `(rule, line, exact)` of every `MUT101` and `MUT111` report, with only the rule's own
/// default selection.
fn tiers(p: &Project) -> Vec<(String, u64, bool)> {
    let (code, stdout, stderr) = p.check(&["--select", "MUT101,MUT111", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["certainty"] == "exact",
            )
        })
        .collect()
}

fn project(name: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app.py", source);
    p
}

fn report(rule: &str, line: u64, exact: bool) -> (String, u64, bool) {
    (rule.to_owned(), line, exact)
}

/// The shape of a parser that reads a dialect from the document it parses: `schema_features`
/// reads `self.raw_obj` on its one path, `parse_files` rebinds it in a loop and then only calls
/// project methods and `list.append` on a list it built.
const PARSER: &str = r#"from functools import cached_property


class Parser:
    def __init__(self, raw_obj: dict[str, str]) -> None:
        self.raw_obj = raw_obj

    @cached_property
    def schema_features(self) -> str:
        return self.raw_obj.get("$schema", "")

    def parse_files(self, documents: list[dict[str, str]]) -> list[bool]:
        results = []
        for document in documents:
            self.raw_obj = document
            results.append(self.ref_siblings_apply())
        return results

    def ref_siblings_apply(self) -> bool:
        return self.schema_features.endswith("2020-12/schema")


class FormatsParser:
    def __init__(self, raw_obj: dict[str, str], *, read_uuid_formats: bool) -> None:
        self.raw_obj = raw_obj
        self.read_uuid_formats = read_uuid_formats

    @cached_property
    def data_formats(self) -> tuple[str, ...]:
        return ("uuid", "uuid7") if self.read_uuid_formats else ("uuid",)

    def parse_files(self, documents: list[dict[str, str]]) -> list[bool]:
        results = []
        for document in documents:
            self.raw_obj = document
            results.append("uuid7" in self.data_formats)
        return results


class Constraints:
    def __init__(self, values: dict[str, int]) -> None:
        self._values = dict(values)

    @cached_property
    def has_constraints(self) -> bool:
        return any(value is not None for value in self._values.values())

    def describe(self) -> str:
        return f"constraints={self.has_constraints}"
"#;

#[test]
fn a_parser_rebinding_what_its_cached_dialect_read_is_exact_when_selected() {
    let p = project("mut101_exact_parser", PARSER);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 15, true), report("MUT111", 20, true)]
    );
    // Both are opt-in: nothing by default. Selected, nothing on `data_formats` (it reads an
    // option set in `__init__`) or on `has_constraints` (no method changes what it reads after
    // `__init__`).
    let (code, stdout, _) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}");
    let (code, stdout, _) = p.check(&[
        "--output-format",
        "concise",
        "--extend-select",
        "MUT101,MUT111",
    ]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("app.py:15:13: MUT101 "), "{stdout}");
    assert!(stdout.contains("app.py:20:16: MUT111 "), "{stdout}");
    assert!(!stdout.contains("app.py:35:"), "{stdout}");
}

/// The holder of every counterexample: `features` reads `self.raw` (`READ` stands for the read),
/// `replace` rebinds it (`WRITE`), then runs `AFTER`.
fn holder(read: &str, write: &str, after: &str, extra: &str) -> String {
    format!(
        r#"import functools


class Holder:
    def __init__(self, raw: dict[str, str], flag: bool) -> None:
        self.raw = raw
        self.flag = flag
        self.items: list[str] = []

    @functools.cached_property
    def features(self) -> str:
        {read}

    def replace(self, raw: dict[str, str], hook) -> None:
        {write}
        {after}

    def look(self) -> str:
        return self.raw.get("k", "")

    def hook(self) -> str:
        return self.raw.get("k", "")
{extra}"#
    )
}

const READ: &str = r#"return self.raw.get("k", "")"#;
const WRITE: &str = "self.raw = raw";

#[test]
fn every_premise_established_makes_an_exact_report() {
    let p = project("mut101_exact_base", &holder(READ, WRITE, "return None", ""));
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
    // Through a `self` method that reads on every path, and as an in-place change of a list
    // built in `__init__`.
    let p = project(
        "mut101_exact_helper",
        &holder("return self.look()", WRITE, "return None", ""),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
    let p = project(
        "mut101_exact_in_place",
        &holder(
            r#"return ",".join(self.items)"#,
            r#"self.items.append("x")"#,
            "return None",
            "",
        ),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
}

#[test]
fn cached_property_stripped_a_subclass_defines_a_plain_property() {
    let extra = "\n\nclass Plain(Holder):\n    @property\n    def features(self) -> str:\n        return \"plain\"\n";
    let p = project(
        "mut101_strip_cached",
        &holder(READ, WRITE, "return None", extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // A subclass that names nothing under the property's name holds no value of it.
    let extra = "\n\nclass Other(Holder):\n    def other(self) -> int:\n        return 1\n";
    let p = project(
        "mut101_strip_cached_holders",
        &holder(READ, WRITE, "return None", extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
}

#[test]
fn plain_write_stripped_an_in_place_change_of_an_attribute_a_class_may_bind_to_code() {
    let in_place = |extra: &str| {
        holder(
            r#"return ",".join(self.items)"#,
            r#"self.items.append("x")"#,
            "return None",
            extra,
        )
    };
    // A subclass binds the attribute to a property, so the plain read the change assumes may run
    // code.
    let extra = "\n\nclass Sub(Holder):\n    @property\n    def items(self):\n        return []\n";
    let p = project("mut101_strip_in_place_property", &in_place(extra));
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // A base heki does not know may bind it too.
    let source = in_place("")
        .replacen(
            "import functools",
            "import functools; from vendor import Base",
            1,
        )
        .replacen("class Holder:", "class Holder(Base):", 1);
    let p = project("mut101_strip_in_place_unknown_base", &source);
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
}

#[test]
fn a_helper_defined_on_both_branches_reads_on_every_path_what_both_read() {
    let source = holder("return self.look()", WRITE, "return None", "").replace(
        "    def look(self) -> str:\n        return self.raw.get(\"k\", \"\")\n",
        "    if __debug__:\n        def look(self) -> str:\n            return self.raw.get(\"k\", \"\")\n    else:\n        def look(self) -> str:\n            return self.raw.get(\"k\", \"\")\n",
    );
    let p = project("mut101_helper_both_branches", &source);
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
}

#[test]
fn reads_on_every_path_stripped_the_read_is_on_one_branch() {
    for read in [
        r#"return self.raw.get("k", "") if self.flag else """#,
        r#"return self.look() if self.flag else """#,
    ] {
        let p = project(
            "mut101_strip_reads",
            &holder(read, WRITE, "return None", ""),
        );
        assert_eq!(tiers(&p), vec![report("MUT101", 15, false)], "{read}");
    }
}

#[test]
fn a_keyed_fill_is_exact_only_when_every_path_reads_its_key() {
    let write = r#"self.raw.setdefault("k", "v")"#;
    for (read, exact) in [
        (READ, true),
        (r#"return "k" in self.raw"#, true),
        (
            r#"return self.raw.get("k") if self.flag else self.raw.get("id")"#,
            false,
        ),
        (
            r#"return "k" in self.raw if self.flag else "id" not in self.raw"#,
            false,
        ),
    ] {
        let p = project("mut101_keyed_fill", &holder(read, write, "return None", ""));
        assert_eq!(tiers(&p), vec![report("MUT101", 15, exact)], "{read}");
    }
    let p = project(
        "mut101_other_key",
        &holder(r#"return self.raw.get("id")"#, write, "return None", ""),
    );
    assert!(tiers(&p).is_empty());
}

/// `**raw` collects the keyword arguments into a new dict whatever its annotation says, so a
/// lookup of it keeps the literal key, and rebinding the attribute is exact as for an annotated
/// dict. A parameter of unknown class may hold a mapping whose lookup reads another key (a
/// case-insensitive one), so a lookup of it reads the whole value.
#[test]
fn only_lookups_of_a_known_dict_keep_the_literal_key() {
    for (read, method) in [
        (READ, "get(self, key, default=None)"),
        (r#"return "k" in self.raw"#, "__contains__(self, key)"),
    ] {
        for keywords in ["**raw", "**raw: Any"] {
            for (write, expected) in [
                (r#"self.raw["other"] = "v""#, vec![]),
                (r#"self.raw["k"] = "v""#, vec![report("MUT101", 15, false)]),
                (WRITE, vec![report("MUT101", 15, true)]),
            ] {
                let source = holder(read, write, "return None", "\nfrom typing import Any\n")
                    .replace(
                        "raw: dict[str, str], flag: bool",
                        &format!("flag: bool, {keywords}"),
                    );
                let p = project("mut101_untyped_keywords", &source);
                assert_eq!(tiers(&p), expected, "{source}");
            }
        }
        let untyped = holder(read, r#"self.raw["other"] = "v""#, "return None", "")
            .replace("raw: dict[str, str]", "raw");
        let p = project("mut101_untyped_lookup", &untyped);
        assert_eq!(tiers(&p), vec![report("MUT101", 15, false)], "{untyped}");
        let extra =
            format!("\n\nclass Custom(dict):\n    def {method}:\n        return self['other']\n");
        let source = holder(read, r#"self.raw["other"] = "v""#, "return None", &extra)
            .replace("flag: bool", "flag: bool, **raw")
            .replace("raw: dict[str, str], ", "");
        let p = project("mut101_keywords_override", &source);
        assert_eq!(tiers(&p), vec![report("MUT101", 15, false)], "{source}");
    }
}

#[test]
fn defaultdict_keeps_key_filtering_for_inherited_lookups() {
    for read in [READ, r#"return "k" in self.raw"#] {
        for (write, expected) in [
            (r#"self.raw["other"] = "v""#, vec![]),
            (r#"self.raw["k"] = "v""#, vec![report("MUT101", 15, false)]),
        ] {
            let source = holder(read, write, "return None", "")
                .replacen("import functools", "import functools, collections", 1)
                .replacen("raw: dict[", "raw: collections.defaultdict[", 1);
            let p = project("mut101_defaultdict_key", &source);
            assert_eq!(tiers(&p), expected, "{source}");
        }
    }
}

/// The builtin lookup consults only "k". A possible override can return a constant
/// without consulting any key, so neither establishes a read of "other".
#[test]
fn a_possible_lookup_override_does_not_establish_a_whole_dict_read() {
    let write = r#"self.raw.setdefault("other", "v")"#;
    for (read, method) in [
        (READ, "get(self, key, default=None)"),
        (r#"return "k" in self.raw"#, "__contains__(self, key)"),
    ] {
        let extra = format!("\n\nclass Custom(dict):\n    def {method}:\n        return True\n");
        let p = project(
            "mut101_uncertain_lookup",
            &holder(read, write, "return None", &extra),
        );
        assert_eq!(tiers(&p), vec![report("MUT101", 15, false)], "{read}");
    }
}

/// The dictionary can inherit the builtin lookup for one operation while a base
/// redirects the other operation to a different entry.
#[test]
fn a_cached_lookup_depends_on_the_whole_dict_when_its_method_is_overridden() {
    let get = r#"def get(self, key, default=None):
        return self["other"]"#;
    let contains = r#"def __contains__(self, key):
        return self["other"] == 1"#;
    for (method, read, stale) in [
        (get, r#"self.raw.get("k")"#, true),
        (get, r#""k" in self.raw"#, false),
        (contains, r#""k" not in self.raw"#, true),
        (contains, r#"self.raw.get("k")"#, false),
    ] {
        let source = format!(
            r#"from functools import cached_property


class Base(dict):
    {method}


class Raw(Base):
    pass


class Machine:
    def __init__(self):
        self.raw = Raw(other=0)

    @cached_property
    def x(self):
        return {read}

    def advance(self):
        self.raw["other"] = 1


def value(m: Machine):
    return m.x
"#
        );
        let p = project("mut101_dict_lookup", &source);
        let expected = if stale {
            vec![report("MUT101", 22, false), report("MUT111", 26, false)]
        } else {
            vec![]
        };
        assert_eq!(tiers(&p), expected, "{source}");
    }
}

/// Project subclasses of `dict` beside the plain dict the attribute holds by its annotation,
/// each with one base outside the project: a library's mixin may define `get` or
/// `__contains__` and read another key, while a standard-library dict class, a `typing` alias,
/// `Generic` and `abc.ABC` define neither.
const DICT_SUBCLASSES: &[(&str, bool)] = &[
    (
        "from vendor_mixins import FallbackMixin\n\n\nclass Options(FallbackMixin, dict):\n    pass\n",
        true,
    ),
    (
        "from collections import OrderedDict\n\n\nclass Options(OrderedDict):\n    pass\n",
        false,
    ),
    (
        "from collections import defaultdict\n\n\nclass Options(defaultdict):\n    pass\n",
        false,
    ),
    (
        "from collections import Counter\n\n\nclass Options(Counter):\n    pass\n",
        false,
    ),
    (
        "from typing import Dict, Generic, TypeVar\n\nT = TypeVar(\"T\")\n\n\nclass Options(Dict[str, str], Generic[T]):\n    pass\n",
        false,
    ),
    (
        "import abc\n\n\nclass Options(abc.ABC, dict):\n    pass\n",
        false,
    ),
];

#[test]
fn a_library_base_of_a_dict_subclass_may_replace_its_lookups() {
    for read in [READ, r#"return "k" in self.raw"#] {
        for (subclass, replaced) in DICT_SUBCLASSES {
            let extra = format!("\n\n{subclass}");
            let source = holder(read, r#"self.raw["other"] = "v""#, "return None", &extra);
            let p = project("mut101_dict_library_base", &source);
            let expected = if *replaced {
                vec![report("MUT101", 15, false)]
            } else {
                vec![]
            };
            assert_eq!(tiers(&p), expected, "{source}");
        }
    }
}

/// `setdefault` of a library's mixin before `dict` may run code of its own (a callback that
/// drops the cached value), so the change is no plain write and the report stays heuristic.
#[test]
fn a_library_base_of_a_dict_subclass_leaves_a_plain_write_unproved() {
    let write = r#"self.raw.setdefault("k", "v")"#;
    let p = project(
        "mut101_dict_setdefault",
        &holder(READ, write, "return None", ""),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
    for (subclass, replaced) in DICT_SUBCLASSES {
        let source = holder(READ, write, "return None", &format!("\n\n{subclass}"));
        let p = project("mut101_dict_setdefault_base", &source);
        assert_eq!(tiers(&p), vec![report("MUT101", 15, !replaced)], "{source}");
    }
}

/// The attribute holds the project subclass by its annotation: its mixin from a library may
/// answer `get` from another entry, which the writer changes.
const LIBRARY_LOOKUP: &str = r#"from functools import cached_property

from vendor_mixins import FallbackMixin


class Options(FallbackMixin, dict):
    pass


class Job:
    def __init__(self, options: Options) -> None:
        self.options = options

    @cached_property
    def timeout(self):
        return self.options.get("timeout")

    def set_default(self, value) -> None:
        self.options["default"] = value


def current(job: Job):
    return job.timeout
"#;

#[test]
fn a_lookup_on_a_subclass_with_a_library_base_reads_the_whole_dict() {
    let p = project("mut101_library_lookup", LIBRARY_LOOKUP);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 19, false), report("MUT111", 23, false)]
    );
    let source = LIBRARY_LOOKUP.replace("(FallbackMixin, dict)", "(dict)");
    let p = project("mut101_library_lookup_plain", &source);
    assert!(tiers(&p).is_empty(), "{source}");
}

#[test]
fn every_implementation_stripped_an_override_does_not_read() {
    let extra = "\n\nclass Other(Holder):\n    def hook(self) -> str:\n        return \"other\"\n";
    let p = project(
        "mut101_strip_dispatch",
        &holder("return self.hook()", WRITE, "return None", extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
}

#[test]
fn plain_write_stripped_a_list_subclass_whose_append_changes_nothing() {
    let extra = "\n\nclass Quiet(list):\n    def append(self, item):\n        return None\n";
    let p = project(
        "mut101_strip_plain",
        &holder(
            r#"return ",".join(self.items)"#,
            r#"self.items.append("x")"#,
            "return None",
            extra,
        ),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
}

#[test]
fn kept_to_the_return_stripped_code_heki_does_not_follow_runs_after_the_write() {
    for after in [
        "hook(self)",
        "print(hook)",
        "await_nothing = [x for x in hook]",
    ] {
        let p = project("mut101_strip_kept", &holder(READ, WRITE, after, ""));
        assert_eq!(tiers(&p), vec![report("MUT101", 15, false)], "{after}");
    }
    // A library call handed a function the module binds again on some paths runs either.
    let extra = "\n\ndef order(item: str) -> str:\n    return item\n\n\ndef reverse(item: str) -> str:\n    return item[::-1]\n\n\nif __debug__:\n    order = reverse\n";
    let p = project(
        "mut101_strip_kept_rebound",
        &holder(READ, WRITE, r#"sorted(["a"], key=order)"#, extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // A removal on one branch of a project call made after the write.
    let extra = "\n\ndef forget(obj: Holder, flag: bool) -> None:\n    if flag:\n        obj.__dict__.pop(\"features\", None)\n";
    let p = project(
        "mut101_strip_kept_callee",
        &holder(READ, WRITE, "forget(self, self.flag)", extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // `iter(f, sentinel)` calls `f` at each step, `iter(xs)` calls nothing.
    let extra = "\n\nLIVE: list[Holder] = []\n\n\ndef drop() -> None:\n    LIVE[-1].__dict__.pop(\"features\", None)\n";
    for (iterated, exact) in [
        ("iter(drop, None)", false),
        ("iter(self.items)", true),
        (r#"iter(input, "q")"#, true),
    ] {
        let after = format!("for _ in {iterated}:\n            pass");
        let p = project("mut101_kept_iter", &holder(READ, WRITE, &after, extra));
        assert_eq!(tiers(&p), vec![report("MUT101", 15, exact)], "{iterated}");
    }
    // Library calls that run no project code keep it.
    let p = project(
        "mut101_kept_library",
        &holder(
            READ,
            WRITE,
            r#"self.items.append(str(1) + ",".join(raw))"#,
            "",
        ),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
}

/// `Holder.replace` rebinds what `features` reads, then runs `after` on `hook`, a test case.
fn after_in_case(after: &str) -> String {
    let extra = "\n\nclass Manager:\n    def __enter__(self) -> None:\n        self.__dict__.pop(\"features\", None)\n\n    def __exit__(self, *exc) -> None:\n        return None\n\n\ndef forget(obj: Holder) -> None:\n    obj.__dict__.pop(\"features\", None)\n";
    holder(READ, WRITE, after, extra)
        .replacen(
            "raw: dict[str, str], hook)",
            "raw: dict[str, str], hook: unittest.TestCase)",
            1,
        )
        .replacen(
            "import functools\n",
            "import functools\nimport unittest\n",
            1,
        )
}

#[test]
fn kept_to_the_return_stripped_code_a_test_case_method_runs_of_its_arguments() {
    // The callable of `assertRaisesRegex` and `assertWarnsRegex` is argument 2 (argument 1 is the
    // regex); the manager of the context-entry methods may be passed by keyword.
    for after in [
        r#"hook.assertRaisesRegex(ValueError, "x", forget, self)"#,
        r#"hook.assertWarnsRegex(Warning, "x", forget, self)"#,
        "hook.enterContext(Manager())",
        "hook.enterContext(cm=Manager())",
        "hook.enterClassContext(cm=Manager())",
    ] {
        let p = project("mut101_strip_case_args", &after_in_case(after));
        assert_eq!(tiers(&p), vec![report("MUT101", 16, false)], "{after}");
    }
    // The same calls with arguments that run nothing of the project keep it.
    let after = r#"hook.assertRaisesRegex(ValueError, "x", len, self.items)"#;
    let p = project("mut101_kept_case_args", &after_in_case(after));
    assert_eq!(tiers(&p), vec![report("MUT101", 16, true)]);
}

/// A class every special method and attribute hook of which is code of the project.
const HOOKED: &str = r#"


class Hooked:
    value = 0

    def __add__(self, other):
        return 0

    def __eq__(self, other):
        return False

    def __hash__(self):
        return 0

    def __contains__(self, item):
        return False

    def __format__(self, spec):
        return ""

    def __getitem__(self, key):
        return 0

    def __bool__(self):
        return True

    def __neg__(self):
        return 0

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return None

    def __getattr__(self, name):
        return 0

    def __setattr__(self, name, value):
        return None


class Plain:
    value = 0


class Boom(Exception):
    def __init__(self) -> None:
        super().__init__("boom")
"#;

#[test]
fn kept_to_the_return_stripped_implicit_calls_of_project_code() {
    // A special method of an operand's class, an attribute hook, raising a class (which
    // constructs it), a class statement, and an import of a project module run code of the
    // project after the write.
    let typed = |class: &str, after: &str| {
        holder(READ, WRITE, after, HOOKED)
            .replacen(
                "raw: dict[str, str], hook)",
                &format!("raw: dict[str, str], hook: {class})"),
                1,
            )
            .replacen(
                "import functools\n",
                "import functools\nimport json\nimport logging\n",
                1,
            )
    };
    for after in [
        "unused = hook + 1",
        "unused = hook == 1",
        "unused = 1 in hook",
        "unused = {hook}",
        r#"unused = f"{hook}""#,
        "unused = hook[0]",
        "unused = -hook",
        "if hook:\n            return None",
        "with hook:\n            pass",
        "unused = hook.missing",
        "hook.value = 1",
        "del hook.value",
        "try:\n            raise Boom\n        except Boom:\n            pass",
        "class Local:\n            pass",
        "import app",
    ] {
        let p = project("mut101_strip_implicit", &typed("Hooked", after));
        assert_eq!(tiers(&p), vec![report("MUT101", 17, false)], "{after}");
    }
    // `from pkg import name` loads the package, whatever the package binds the name to: here the
    // function of `pkg.impl`, or of the submodule of the same name.
    for (init, module) in [
        ("from pkg.impl import parse\n", "pkg/impl.py"),
        ("from .parse import parse\n", "pkg/parse.py"),
    ] {
        let p = project(
            "mut101_strip_from_package",
            &typed("Plain", "from pkg import parse"),
        );
        p.write("pkg/__init__.py", init)
            .write(module, "def parse():\n    return None\n");
        assert_eq!(tiers(&p), vec![report("MUT101", 17, false)], "{init}");
    }
    // An attribute of a value that may be of either class runs the hook of one.
    let p = project(
        "mut101_strip_union_attr",
        &typed("Hooked | Plain", "unused = hook.value"),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 17, false)]);
    // An attribute of a value of unknown class may be a property of the project.
    let p = project(
        "mut101_strip_unknown_attr",
        &holder(READ, WRITE, "unused = hook.value", HOOKED),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // The same on builtin values and on classes without such methods run no code of the project.
    for after in [
        "unused = hook == 1",
        "unused = len(raw) + 1",
        r#"unused = "%d" % len(raw)"#,
        "unused = {len(raw)}",
        r#"unused = {"k": 1}["k"]"#,
        "unused = [len(raw)][0:1]",
        "unused = hook.value",
        "unused = Plain.value",
        "unused = self.__class__",
        "unused = raw.get",
        "unused = json.dumps",
        r#"unused = "abc".upper"#,
        "hook.value = 1",
        "Plain.value = 1",
        "total = 0\n        for key in raw:\n            total += 1",
        "if raw:\n            return None",
        "import json",
    ] {
        let p = project("mut101_kept_implicit", &typed("Plain", after));
        assert_eq!(tiers(&p), vec![report("MUT101", 17, true)], "{after}");
    }
    // An attribute of an object of a library class the catalog covers, read or stored, is a
    // call of that library handed no project code.
    for after in ["unused = hook.level", "hook.level = 10"] {
        let p = project("mut101_kept_library_attr", &typed("logging.Logger", after));
        assert_eq!(tiers(&p), vec![report("MUT101", 17, true)], "{after}");
    }
}

/// What a writer reaches besides `self`: another holder, a class with no property of the
/// name, a registry holding a holder, a module list of them, and project generators.
const REFERENCES: &str = r#"


class Plain:
    value = 0


class Registry:
    def __init__(self, current: Holder) -> None:
        self.current = current

    def reset(self) -> None:
        self.current.features = "replaced"


HOLDERS: list[Holder] = []
REGISTRY = Registry(Holder({}, False))


def reset() -> None:
    REGISTRY.reset()


def drop(h: Holder) -> None:
    del h.features


def take(*args) -> None:
    return None


def rows(h: Holder) -> Iterator[int]:
    del h.features
    yield 1


class Truthy:
    def __bool__(self) -> bool:
        return True


class Text(str):
    def __len__(self) -> int:
        return 1


class Hooked:
    def __eq__(self, other):
        return Truthy()

    def __hash__(self) -> int:
        return 0

    def __format__(self, spec: str) -> str:
        return Text("x")

    def __str__(self) -> str:
        return Text("x")

    def __repr__(self) -> str:
        return "hooked"

    def __iter__(self):
        return iter((1, 2))

    def __index__(self) -> int:
        return 1


class Mode(enum.Enum):
    A = 1


class Desc:
    def __set__(self, obj, value) -> None:
        return None


class WithDesc:
    q = Desc()
    value = 0


class Kind(object):
    pass


class Names(list):
    pass


class Table(dict):
    pass


class Failure(Exception):
    pass
"#;

/// `holder` whose writer runs `before` ahead of the write and `after` it, and takes another
/// holder (`other`), a `Plain`, a `Hooked` (`hook`), a `Mode`, a `WithDesc`, an iterator, a
/// value heki does not know (`exc`), values of unions, a set, a `Kind`, an exception, and
/// `*others`. The write is on line 18.
fn reaching(before: &str, after: &str) -> String {
    holder(
        READ,
        &format!("{before}\n        {WRITE}"),
        after,
        REFERENCES,
    )
    .replacen(
        "import functools\n",
        "import enum\nimport functools\nfrom typing import Iterator\n",
        1,
    )
    .replacen(
        "raw: dict[str, str], hook)",
        "raw: dict[str, str], hook: \"Hooked\", other: \"Holder\", plain: \"Plain\", \
         mode: \"Mode\", w: \"WithDesc\", items: Iterator[str], exc, \
         either: \"Holder | Plain\", mixed: dict[str, str] | list[str], n: int | None, \
         tags: set[str], kind: \"Kind\", error: \"Failure\", names: \"list[str] | Names\", \
         *others)",
        1,
    )
}

#[test]
fn kept_to_the_return_stripped_stores_and_deletions_through_other_references() {
    // A store or a deletion of the property's name through any reference that may be the
    // holder replaces or removes the value, as do a change of an object's `__dict__` under the
    // name, through `setattr`, a store of its `__dict__` or `__class__`, and an item of its
    // `__dict__` under a key heki does not know.
    for after in [
        r#"other.features = "replacement""#,
        r#"HOLDERS[0].features = "x""#,
        "def inner():\n            other.features = \"x\"\n        inner()",
        r#"others[0].features = "x""#,
        "reset()",
        r#"setattr(other, "features", "x")"#,
        r#"other.__dict__["features"] = "x""#,
        r#"vars(other)["features"] = "x""#,
        r#"other.__dict__.update(features="x")"#,
        "del other.features",
        r#"del other.__dict__["features"]"#,
        "other.__dict__ = {}",
        "other.__class__ = Holder",
        r#"other.__dict__[exc] = "x""#,
        "del other.__dict__[exc]",
        "del other.__dict__[str(len(raw))]",
        r#"either.features = "x""#,
        "w.q = 1",
    ] {
        let p = project("mut101_strip_references", &reaching("", after));
        assert_eq!(tiers(&p), vec![report("MUT101", 18, false)], "{after}");
    }
    // A name no property getter has, an object whose classes have no property of the name, a
    // dict that is no `__dict__`, and an attribute no descriptor binds.
    for after in [
        "other.flag = True",
        r#"plain.features = "x""#,
        "del plain.features",
        r#"other.__dict__["unrelated"] = "x""#,
        r#"del other.__dict__["unrelated"]"#,
        r#"{"k": 1}["features"] = 1"#,
        "w.value = 1",
    ] {
        let p = project("mut101_kept_references", &reaching("", after));
        assert_eq!(tiers(&p), vec![report("MUT101", 18, true)], "{after}");
    }
}

#[test]
fn kept_to_the_return_stripped_values_whose_class_is_not_established() {
    // A comparison or a conversion gives what a method of the operand's class returns, whose
    // truth test may run code of the project after the write; a generator, a value annotated
    // with an abstract class, an unpacking, a call's `*` argument, an in-place `+=`, a sequence
    // repeated, and a builtin container's comparison or string run code of the operands, of
    // their items, or of the generator's body; a library class's operator runs the library's,
    // handed an instance of the project; a raise of a value heki cannot class may construct it.
    for (before, after) in [
        ("flag = hook == 0", "if flag:\n            pass"),
        (r#"text = f"{hook}""#, "if text:\n            pass"),
        ("text = str(hook)", "if text:\n            pass"),
        (
            "gen = (drop(self) for _ in range(1))",
            "for _ in gen:\n            pass",
        ),
        ("it = rows(self)", "next(it)"),
        ("", "next(items)"),
        ("", "first, second = hook"),
        ("", "take(*hook)"),
        ("", "self.items += hook"),
        ("", "unused = [0] * hook"),
        ("", "unused = [hook] == [1]"),
        ("", "unused = [hook] < [1]"),
        // A dict compares a key with each key it holds under an equal hash, of classes heki
        // does not establish, and so does a set's union with each item.
        ("", r#"unused = raw["k"]"#),
        ("", "unused = mixed[0]"),
        ("", r#"unused = tags | {"x"}"#),
        ("", "unused = str([hook])"),
        ("", "if mode == Mode.A:\n            pass"),
        (
            "",
            "try:\n            raise exc\n        except Exception:\n            pass",
        ),
        (
            "",
            "try:\n            raise ValueError(\"x\") from exc\n        except Exception:\n            pass",
        ),
    ] {
        let p = project("mut101_strip_established", &reaching(before, after));
        assert_eq!(tiers(&p), vec![report("MUT101", 18, false)], "{after}");
    }
    // The same on values heki builds or whose classes run `object`'s or a builtin type's own.
    for (before, after) in [
        ("flag = len(raw) == 0", "if flag:\n            pass"),
        ("flag = self.flag == True", "if flag:\n            pass"),
        ("flag = plain == other", "if flag:\n            pass"),
        ("flag = n == 1", "if flag:\n            pass"),
        ("flag = mixed == {}", "if flag:\n            pass"),
        ("flag = kind == kind", "if flag:\n            pass"),
        ("", r#"names.append("x")"#),
        ("", r#"unused = Table.fromkeys(["a"])"#),
        (
            "",
            "try:\n            raise error\n        except Exception:\n            pass",
        ),
        (r#"text = f"{len(raw)}""#, "if text:\n            pass"),
        ("text = str(self.flag)", "if text:\n            pass"),
        ("count = len(raw)", "if -count < 0:\n            pass"),
        ("", "first, second = (1, 2)"),
        ("", "unused = [0] * len(raw)"),
        ("", "unused = [len(raw)] == [1]"),
        ("", "unused = [len(raw)] < [1]"),
        ("", "unused = [len(raw)] <= [1]"),
        ("", "unused = str([len(raw)])"),
        (
            "",
            "try:\n            raise ValueError(\"x\") from None\n        except Exception:\n            pass",
        ),
    ] {
        let p = project("mut101_kept_established", &reaching(before, after));
        assert_eq!(
            tiers(&p),
            vec![report("MUT101", 18, true)],
            "{before} / {after}"
        );
    }
}

/// A holder whose `add` runs `write`, a generator that removes the cached value between two
/// items, and a reader of the value.
fn writing(write: &str) -> String {
    format!(
        r#"from collections.abc import Iterator
from functools import cached_property


class Key:
    def __hash__(self) -> int:
        return 0


class Holder:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.counts: dict[Key, int] = {{}}

    @cached_property
    def snapshot(self) -> int:
        return len(self.items) + len(self.counts)

    def add(self, parts: Iterator[int], key: Key) -> None:
        {write}


def forgetting(holder: Holder) -> Iterator[int]:
    yield 1
    del holder.snapshot
    yield 2


def total(holder: Holder) -> int:
    return holder.snapshot
"#
    )
}

#[test]
fn kept_to_the_return_stripped_code_the_writing_instruction_runs() {
    // The writing instruction itself may run code of the project while it changes the value:
    // iterating its argument (which may remove the cached value between two items) or hashing
    // a key.
    for write in [
        "self.items.extend(parts)",
        "self.items.extend(forgetting(self))",
        "self.counts[key] = 1",
    ] {
        let p = project("mut101_strip_writing", &writing(write));
        assert_eq!(
            tiers(&p),
            vec![report("MUT101", 20, false), report("MUT111", 30, false)],
            "{write}"
        );
    }
    let p = project("mut101_kept_writing", &writing("self.items.extend([1, 2])"));
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 20, true), report("MUT111", 30, true)]
    );
}

/// A reader of `features`, and the classes it may read it on.
fn reader(body: &str, extra: &str) -> String {
    holder(
        READ,
        WRITE,
        "return None",
        &format!("{extra}\n\ndef check(obj: Holder) -> bool:\n    {body}\n"),
    )
}

#[test]
fn mut111_is_exact_when_every_class_of_the_object_runs_an_exact_write() {
    let p = project(
        "mut111_exact",
        &reader(r#"return obj.features.startswith("x")"#, ""),
    );
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 15, true), report("MUT111", 26, true)]
    );
}

#[test]
fn runs_the_writer_stripped_a_subclass_replaces_the_writer() {
    let extra = "\n\nclass Sibling(Holder):\n    def replace(self, raw, hook) -> None:\n        return None\n";
    let p = project(
        "mut111_strip_runs",
        &reader(r#"return obj.features.startswith("x")"#, extra),
    );
    let found = tiers(&p);
    assert!(found.contains(&report("MUT101", 15, true)), "{found:?}");
    assert!(found.iter().all(|r| r.0 != "MUT111" || !r.2), "{found:?}");
}

#[test]
fn reads_the_property_stripped_a_name_the_code_does_not_show() {
    let p = project(
        "mut111_strip_reads",
        &reader(
            r#"return bool(getattr(obj, "".join(("feat", "ures"))))"#,
            "",
        ),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, true)]);
}

/// `holder` with the cached property's decorator imported by `import` and written `decorator`
/// (the import stays on the first line).
fn holder_decorated(import: &str, decorator: &str, extra: &str) -> String {
    holder(READ, WRITE, "return None", extra)
        .replacen("import functools", import, 1)
        .replacen("@functools.cached_property", decorator, 1)
}

#[test]
fn cached_property_only_of_a_decorator_the_catalog_lists() {
    let cases = [
        // A library's decorator the catalog lists, and `functools`' under an alias.
        (
            "django",
            "from django.utils.functional import cached_property",
            "@cached_property",
            "",
            true,
        ),
        (
            "alias",
            "from functools import cached_property as memo",
            "@memo",
            "",
            true,
        ),
        // A `cached_property` of a library the catalog does not list.
        (
            "lookalike",
            "from mylib import cached_property",
            "@cached_property",
            "",
            false,
        ),
        // Werkzeug keeps the value in a slot on an instance without a `__dict__`.
        (
            "werkzeug",
            "from werkzeug.utils import cached_property",
            "@cached_property",
            "",
            true,
        ),
        (
            "werkzeug_slots",
            "from werkzeug.utils import cached_property",
            "@cached_property",
            "\n\nclass Slotted(Holder):\n    __slots__ = (\"_cache_features\",)\n",
            false,
        ),
    ];
    for (name, import, decorator, extra, exact) in cases {
        let p = project(
            &format!("mut101_cached_{name}"),
            &holder_decorated(import, decorator, extra),
        );
        assert_eq!(tiers(&p), vec![report("MUT101", 15, exact)], "{name}");
    }
}

#[test]
fn plain_write_stripped_a_base_heki_does_not_know() {
    // In the writer's own class: the base may define `__setattr__` or a data descriptor.
    let source = holder(READ, WRITE, "return None", "")
        .replacen(
            "import functools",
            "import functools; from vendor import Base",
            1,
        )
        .replacen("class Holder:", "class Holder(Base):", 1);
    let p = project("mut101_strip_unknown_base", &source);
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // In a project subclass that may be the instance's class, after the class that defines the
    // property (so the getter is still the first definition along its MRO).
    let extra = "\n\nfrom vendor import Mixin\n\n\nclass Traced(Holder, Mixin):\n    pass\n";
    let p = project(
        "mut101_strip_unknown_subclass_base",
        &holder(READ, WRITE, "return None", extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
}

#[test]
fn setup_steps_stay_heuristic() {
    // A finalizer: no read of the instance follows it.
    let source = holder(READ, WRITE, "return None", "")
        .replacen(
            "def replace(self, raw: dict[str, str], hook) -> None:",
            "def __del__(self) -> None:",
            1,
        )
        .replacen(
            "        self.raw = raw\n        return None\n",
            "        self.raw = {}\n        return None\n",
            1,
        );
    let p = project("mut101_setup_finalizer", &source);
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // A step of two-phase setup: a method `__init__` calls on the instance.
    let source = holder(READ, WRITE, "return None", "").replacen(
        "        self.items: list[str] = []\n",
        "        self.items: list[str] = []\n        self.replace(raw, None)\n",
        1,
    );
    let p = project("mut101_setup_two_phase", &source);
    assert_eq!(tiers(&p), vec![report("MUT101", 16, false)]);
    // Lazy setup through a second cached property that nothing invalidates, which the property's
    // getter reads on every path.
    let lazy = r#"import functools


class Holder:
    def __init__(self, raw: dict[str, str]) -> None:
        self.raw = raw

    @functools.cached_property
    def loaded(self) -> bool:
        self.raw = {"k": "v"}
        return True

    @functools.cached_property
    def features(self) -> str:
        if self.loaded:
            return self.raw.get("k", "")
        return self.raw.get("k", "")
"#;
    let p = project("mut101_setup_lazy", lazy);
    assert_eq!(tiers(&p), vec![report("MUT101", 10, false)]);
    // Once the property's getter does not read it, the write is exact.
    let p = project(
        "mut101_setup_lazy_unread",
        &lazy.replace(
            "        if self.loaded:\n            return self.raw.get(\"k\", \"\")\n",
            "",
        ),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 10, true)]);
    // A function of the project that removes the lazy property's value by name, whatever else
    // it may run there, makes its getter run again: the write is no setup step.
    let p = project(
        "mut101_setup_lazy_removed",
        &format!("{lazy}\n\ndef forget(obj) -> None:\n    del obj.loaded\n"),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 10, true)]);
}

#[test]
fn cached_property_stripped_by_a_subclass() {
    // A subclass with a metaclass of its own may turn the attribute into a descriptor.
    let extra =
        "\n\nclass Meta(type):\n    pass\n\n\nclass Sub(Holder, metaclass=Meta):\n    pass\n";
    let p = project(
        "mut101_strip_sub_metaclass",
        &holder(READ, WRITE, "return None", extra),
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 15, false)]);
    // A subclass that runs no write and defines the name as a plain property: the write's claim
    // holds on the classes that run it, but a reader of an object that may be of the subclass
    // may read no cached value.
    let extra = "\n\nclass Sub(Holder):\n    @property\n    def features(self) -> str:\n        return \"plain\"\n\n    def replace(self, raw: dict[str, str], hook) -> None:\n        return None\n";
    let p = project(
        "mut111_strip_sub_plain",
        &reader(r#"return obj.features.startswith("x")"#, extra),
    );
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 15, true), report("MUT111", 35, false)]
    );
}

/// `(rule, exact)` of every `MUT101` and `MUT111` report of `source` as the project's one file.
fn abc_tiers(name: &str, source: &str) -> Vec<(String, bool)> {
    let p = project(name, source);
    (tiers(&p).into_iter())
        .map(|(rule, _, exact)| (rule, exact))
        .collect()
}

fn both(exact: bool) -> Vec<(String, bool)> {
    vec![("MUT101".to_owned(), exact), ("MUT111".to_owned(), exact)]
}

#[test]
fn kept_to_the_return_stripped_the_classes_a_container_abc_value_may_be() {
    // Each counterexample of `tests/difftest/container_abcs/`, which
    // `container_abc_counterexamples.py` runs on CPython: a class a value of the ABC may be
    // (deriving from the ABC, from `UserDict`, or from `list`; registered; behind a `register`
    // heki cannot resolve or a `__subclasshook__`; any class, for a structural ABC) removes the
    // cached value while the writer iterates the value.
    let dir = common::repo_root().join("tests/difftest/container_abcs");
    let mut cases: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    cases.sort();
    assert_eq!(cases.len(), 8, "{cases:?}");
    for path in cases {
        let case = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let source = std::fs::read_to_string(&path).unwrap();
        assert_eq!(abc_tiers("mut101_abc_case", &source), both(false), "{case}");
        // Without the classes that make the case, every premise is established; a structural
        // ABC establishes none.
        let base = format!(
            "{}def forget() -> None:\n    return None\n",
            &source[..source.find("def forget").unwrap()]
        );
        let exact = case != "structural_abc";
        assert_eq!(abc_tiers("mut101_abc_base", &base), both(exact), "{case}");
    }
}

/// A writer that leaves the cached property stale and then uses `rows`, annotated `annotation`
/// (imported by `import`), as `using` says; a reader of the property; and `classes`.
fn abc_writer(import: &str, annotation: &str, using: &str, classes: &str) -> String {
    format!(
        r#"{import}
from functools import cached_property


class Holder:
    def __init__(self, raw: dict[str, str]) -> None:
        self.raw = raw

    @cached_property
    def features(self) -> str:
        return self.raw.get("k", "")

    def replace(self, raw: dict[str, str], rows: {annotation}) -> None:
        self.raw = raw
        {using}


def read(holder: Holder) -> str:
    return holder.features
{classes}"#
    )
}

const ITERATES: &str = "for _ in rows:\n            pass";

#[test]
fn kept_to_the_return_established_on_values_of_nominal_container_abcs() {
    // A value of a nominal ABC of a family the project leaves closed is one of the family's
    // builtins, or of a class outside the project taken to run what they run: iterating it,
    // measuring it, testing it, indexing it, and calling a method of the ABC run nothing of
    // the project. So do the classes of the project that bind none of what the use runs.
    let uses = [
        (
            "from collections.abc import Mapping",
            "Mapping[str, str]",
            ITERATES,
        ),
        (
            "from typing import Mapping",
            "Mapping[str, str]",
            "unused = len(rows)",
        ),
        (
            "from typing import MutableMapping",
            "MutableMapping[str, str]",
            "if rows:\n            pass",
        ),
        (
            "from collections.abc import Mapping",
            "Mapping[str, str]",
            "unused = rows.keys()",
        ),
        (
            "from collections.abc import Sequence",
            "Sequence[str]",
            "unused = rows[0]",
        ),
        (
            "from collections.abc import Sequence",
            "Sequence[str]",
            ITERATES,
        ),
        (
            "from collections.abc import MutableSequence",
            "MutableSequence[str]",
            "unused = len(rows)",
        ),
        (
            "from typing import AbstractSet",
            "AbstractSet[str]",
            ITERATES,
        ),
        (
            "from collections.abc import MutableSet",
            "MutableSet[str]",
            "unused = len(rows)",
        ),
    ];
    let bystanders = [
        "",
        "\n\nclass Table(dict):\n    def total(self) -> int:\n        return 0\n",
        "\n\nclass Pair(tuple):\n    def total(self) -> int:\n        return 0\n",
        "\n\nfrom typing import NamedTuple\n\n\nclass Point(NamedTuple):\n    x: int\n",
    ];
    for (import, annotation, using) in uses {
        for classes in bystanders {
            let source = abc_writer(import, annotation, using, classes);
            assert_eq!(
                abc_tiers("mut101_abc_kept", &source),
                both(true),
                "{annotation} / {using} / {classes}"
            );
        }
    }
}

#[test]
fn kept_to_the_return_stripped_where_an_implementer_may_run_the_use() {
    let mapping = "from collections.abc import Mapping";
    let cases = [
        // A project class deriving from the ABC inherits its `get`, Python code that runs
        // `__getitem__` of the class.
        (
            mapping,
            "Mapping[str, str]",
            r#"unused = rows.get("k")"#,
            "\n\nclass Rows(Mapping):\n    def __getitem__(self, key):\n        return 1\n\n    \
             def __len__(self):\n        return 0\n\n    def __iter__(self):\n        \
             return iter(())\n",
        ),
        // Through `UserDict`, `UserList`, and `ChainMap`, whose methods CPython derives from the
        // mutable ABCs; and a `list` subclass is a `Sequence`.
        (
            "from collections import UserDict\nfrom collections.abc import Mapping",
            "Mapping[str, str]",
            "unused = len(rows)",
            "\n\nclass Rows(UserDict):\n    def __len__(self):\n        return 0\n",
        ),
        (
            "from collections import UserList\nfrom collections.abc import Sequence",
            "Sequence[str]",
            ITERATES,
            "\n\nclass Rows(UserList):\n    pass\n",
        ),
        (
            "from collections import ChainMap\nfrom collections.abc import MutableMapping",
            "MutableMapping[str, str]",
            ITERATES,
            "\n\nclass Rows(ChainMap):\n    pass\n",
        ),
        (
            "from collections.abc import Sequence",
            "Sequence[str]",
            "unused = rows[0]",
            "\n\nclass Rows(list):\n    def __getitem__(self, i):\n        return 0\n",
        ),
        // A class registered by a decorator, or with a project subclass of the ABC.
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\n@Mapping.register\nclass Rows:\n    def __iter__(self):\n        \
             return iter(())\n",
        ),
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\nclass Base(Mapping):\n    pass\n\n\nclass Rows:\n    def __iter__(self):\n        \
             return iter(())\n\n\nBase.register(Rows)\n",
        ),
        // A `register` reached through a module path, and one bound to a name first.
        (
            "import collections.abc",
            "collections.abc.Mapping[str, str]",
            ITERATES,
            "\n\nclass Rows:\n    def __iter__(self):\n        return iter(())\n\n\n\
             collections.abc.Mapping.register(Rows)\n",
        ),
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\nclass Rows:\n    def __iter__(self):\n        return iter(())\n\n\n\
             def setup() -> None:\n    register = Mapping.register\n    register(Rows)\n",
        ),
        // A `register` bound to a module-level name and called by another function, passed on
        // as a value, or bound differently on two paths.
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\nclass Rows:\n    def __iter__(self):\n        return iter(())\n\n\n\
             register_mapping = Mapping.register\n\n\ndef setup() -> None:\n    \
             register_mapping(Rows)\n",
        ),
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\nregister_mapping = Mapping.register\n\n\ndef setup(call) -> None:\n    \
             call(register_mapping)\n",
        ),
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\nif __debug__:\n    register_mapping = Mapping.register\nelse:\n    \
             register_mapping = print\n\n\ndef setup(rows) -> None:\n    \
             register_mapping(rows)\n",
        ),
        // A class registered with the mutable ABC is a value of the read-only one too.
        (
            mapping,
            "Mapping[str, str]",
            ITERATES,
            "\n\nfrom collections.abc import MutableMapping\n\n\nclass Rows:\n    \
             def __iter__(self):\n        return iter(())\n\n\nMutableMapping.register(Rows)\n",
        ),
    ];
    for (import, annotation, using, classes) in cases {
        let source = abc_writer(import, annotation, using, classes);
        assert_eq!(
            abc_tiers("mut101_abc_strip", &source),
            both(false),
            "{annotation} / {using} / {classes}"
        );
    }
    // A class registered with the read-only ABC is no value of the mutable one, and a class of
    // another family is none of this one's.
    for (annotation, classes) in [
        (
            "MutableMapping[str, str]",
            "\n\nclass Rows:\n    def __iter__(self):\n        return iter(())\n\n\n\
             Mapping.register(Rows)\n",
        ),
        (
            "MutableMapping[str, str]",
            "\n\nclass Rows(list):\n    def __iter__(self):\n        return iter(())\n",
        ),
    ] {
        let source = abc_writer(
            "from collections.abc import Mapping, MutableMapping",
            annotation,
            ITERATES,
            classes,
        );
        assert_eq!(
            abc_tiers("mut101_abc_other", &source),
            both(true),
            "{annotation} / {classes}"
        );
    }
}

const LOCALE_MIXIN: &str = r#"from functools import cached_property


class LocaleMixin:
    @cached_property
    def by_getattr(self) -> bool:
        return getattr(self, "model", None) is not None

    @cached_property
    def by_attribute(self) -> bool:
        return self.model is not None

    @cached_property
    def by_call(self) -> bool:
        return self.get_model() is not None
"#;

const LOCALE_VIEWS: &str = r#"from pkg.mixins import LocaleMixin


class View:
    def __init__(self, **kwargs: object) -> None:
        self.kwargs = kwargs


class EditView(LocaleMixin, View):
    model = None

    def get_model(self) -> object:
        return None

    def get_object(self) -> object:
        self.kwargs["pk"] = 1
        return self.kwargs


class DeleteView(LocaleMixin, View):
    model = None

    def get_model(self) -> object:
        return None

    def get_object(self) -> object:
        self.kwargs["pk"] = 2
        return self.kwargs


class PlainView(LocaleMixin, View):
    def __init__(self, **kwargs: object) -> None:
        super().__init__(**kwargs)
        self.model = None

    def get_model(self) -> object:
        return self.model

    def get_object(self) -> object:
        self.kwargs["pk"] = 3
        return self.kwargs
"#;

const LOCALE_TASKS: &str = r#"from pkg.views import EditView


class EditTask(EditView):
    @property
    def model(self) -> object:
        return self.kwargs.get("model")

    def get_model(self) -> object:
        return self.kwargs.get("model")
"#;

const LOCALE_READERS: &str = r#"from pkg.views import DeleteView, EditView


def edit_enabled(view: EditView) -> bool:
    return view.by_getattr


def delete_enabled(view: DeleteView) -> bool:
    return view.by_getattr
"#;

/// A mixin's cached property reads `self.model` (as `getattr(self, "model", None)`, as an
/// attribute, and through `self.get_model()`). It reads the attribute a writer changes only on
/// the instances that run a definition reading it: an `EditTask` (a subclass of `EditView` in
/// another module) runs `EditView.get_object` and its own `model`. When that getter reads
/// `pk`, `EditView`'s write is reported and so is a reader of an `EditView`.
/// `DeleteView` names `model = None` and
/// `PlainView` stores `self.model`, so neither runs the `model` of `EditTask`, a class outside
/// their MRO and their subclasses.
#[test]
fn self_reads_of_a_cached_property_follow_the_writers_instances() {
    let p = Project::new("mut101_self_reads_on_instances");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/mixins.py", LOCALE_MIXIN)
        .write("pkg/views.py", LOCALE_VIEWS)
        .write("pkg/tasks.py", LOCALE_TASKS)
        .write("pkg/readers.py", LOCALE_READERS);
    // The task reads only `model`, while the view writes `pk`.
    assert!(tiers(&p).is_empty());
    p.write("pkg/tasks.py", &LOCALE_TASKS.replace("\"model\"", "\"pk\""));
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
    // `Project::check` runs with `--fail-on warning`.
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/readers.py:5:12: MUT111 [warning, heuristic] `edit_enabled` reads `by_getattr`, which `EditView.get_object` can leave stale",
            "pkg/views.py:16:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `by_attribute`, without invalidating it",
            "pkg/views.py:16:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `by_call`, without invalidating it",
            "pkg/views.py:16:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `by_getattr`, without invalidating it",
        ],
        "{stdout}"
    );
}

const INSTALLED_HELPERS: &str = r#"class Source:
    def read(self) -> object:
        return self.source


class Sizes:
    @staticmethod
    def length(holder) -> int:
        return len(holder.source)
"#;

const INSTALLED_READERS: &str = r#"from __future__ import annotations

import os
from functools import cached_property

from pkg.helpers import Sizes, Source

_read = Source.read


class SourceMixin:
    @cached_property
    def size(self) -> int:
        return len(self.read())


class Installed(SourceMixin):
    read = Source.read

    def __init__(self, source: list[int]) -> None:
        self.source = source

    def set_source(self, source: list[int]) -> None:
        self.source = source


class Constant(SourceMixin):
    unused = Source.read

    def __init__(self, source: list[int]) -> None:
        self.source = source

    def read(self) -> object:
        return []

    def set_source(self, source: list[int]) -> None:
        self.source = source


class Switched(SourceMixin):
    def read(self) -> object:
        return []

    if os.environ.get("RAW"):
        read = Source.read

    def __init__(self, source: list[int]) -> None:
        self.source = source

    def set_source(self, source: list[int]) -> None:
        self.source = source


class Base:
    read = _read


class Inherited(Base):
    def __init__(self, source: list[int]) -> None:
        self.source = source

    @cached_property
    def size(self) -> int:
        return len(self.read())

    def set_source(self, source: list[int]) -> None:
        self.source = source


class Quiet:
    def __init__(self, source: list[int]) -> None:
        self.source = source

    def read(self) -> object:
        return []

    @cached_property
    def size(self) -> int:
        return len(self.read())

    def set_source(self, source: list[int]) -> None:
        self.source = source


class Loud(Quiet):
    read = Source.read


class Measured:
    measure = staticmethod(Sizes.length)

    def __init__(self, source: list[int], other: Measured) -> None:
        self.source = source
        self.other = other

    @cached_property
    def size(self) -> int:
        return self.measure(self.other)

    def set_source(self, source: list[int]) -> None:
        self.source = source
"#;

const INSTALLED_KEYS: &str = r#"from pkg.helpers import Source


class Item:
    key = Source.read

    def __init__(self, source: str) -> None:
        self.source = source

    def __hash__(self) -> int:
        return hash(self.key())

    def rename(self, source: str) -> None:
        self.source = source
"#;

/// A cached property (and a `__hash__`) calls `self.read()`, a method of a class of another
/// module that a class body installs (`read = Source.read`, or a module alias of it): an
/// instance runs it when its class installs it (on one path after its own `def`, `Switched`, it
/// may run either), a base along its MRO does (`Inherited`), or a subclass does (`Loud` of
/// `Quiet`), so the write of the attribute it reads is reported there. `Constant` finds its own
/// `read`: a sibling's installed method never runs on it, nor the one it installs under another
/// name (`unused`), which `self.read()` does not look up. `Measured` installs one in
/// `staticmethod`, which binds no instance: it reads the attribute of the object the call
/// passes.
#[test]
fn self_reads_through_a_method_a_class_installs() {
    let p = Project::new("mut101_installed_methods");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/helpers.py", INSTALLED_HELPERS)
        .write("pkg/readers.py", INSTALLED_READERS)
        .write("pkg/keys.py", INSTALLED_KEYS);
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT107", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/keys.py:14:9: MUT107 [warning, heuristic] `Item.rename` rebinds `self.source` outside initialization, and `Item.__hash__` reads it",
            "pkg/readers.py:24:9: MUT101 [warning, heuristic] `Installed.set_source` rebinds `self.source`, read by `@cached_property` `size`, without invalidating it",
            "pkg/readers.py:51:9: MUT101 [warning, heuristic] `Switched.set_source` rebinds `self.source`, read by `@cached_property` `size`, without invalidating it",
            "pkg/readers.py:67:9: MUT101 [error] `Inherited.set_source` rebinds `self.source`, read by `@cached_property` `size`, without invalidating it",
            "pkg/readers.py:82:9: MUT101 [warning, heuristic] `Quiet.set_source` rebinds `self.source`, read by `@cached_property` `size`, without invalidating it",
        ],
        "{stdout}"
    );
}

/// The writer's body runs as written when it runs (**Kept to the return**): a decorator outside
/// those that keep the call may wrap it in code that runs after the body returns. `clears`
/// removes the cached value after the method, so nothing stays stale, and an imported decorator
/// heki does not read may do the same: both leave the reports heuristic. `typing.final` and
/// `abc.abstractmethod` return the method itself, the builtin `property` calls its setter as
/// written, and a getter of `builtins` or `functools` stores nothing under another name. A
/// setter of a descriptor heki does not know, or a `cached_property` known only by its name, may
/// run code of its own.
#[test]
fn a_decorated_writer_runs_as_written_only_through_known_decorators() {
    let write = "def reset(self, items):\n        self.items = items";
    let setter = "@property\n    def view(self):\n        return self.items\n\n    @view.setter\n    def view(self, items):\n        self.items = items";
    let getter = "@property\n    def refreshed(self):\n        self.items = list(self.items)\n        return self.items";
    // The method, the line of its write after the method's first line, and the tier.
    let cases = [
        (format!("@clears\n    {write}"), 2, false),
        (format!("@transactional\n    {write}"), 2, false),
        (format!("@final\n    {write}"), 2, true),
        (format!("@abstractmethod\n    {write}"), 2, true),
        (setter.to_owned(), 6, true),
        (setter.replace("@property", "@hybrid"), 6, false),
        (getter.to_owned(), 2, true),
        (getter.replace("@property", "@cached_property"), 2, true),
        (getter.replace("@property", "@cached"), 2, false),
    ];
    let template = r#"import functools
from abc import abstractmethod
from functools import cached_property
from typing import final

from vendor import cached_property as cached, hybrid, transactional


def clears(fn):
    @functools.wraps(fn)
    def wrapper(self, *args, **kwargs):
        try:
            return fn(self, *args, **kwargs)
        finally:
            self.__dict__.pop("size", None)
    return wrapper


class Bag:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.items)

    METHOD


def show(bag: Bag):
    return bag.size
"#;
    let line_of = |text: &str, needle: &str| {
        u64::try_from(text.lines().position(|l| l.trim() == needle).unwrap() + 1).unwrap()
    };
    let method_line = line_of(template, "METHOD");
    for (method, offset, exact) in cases {
        let source = template.replace("METHOD", &method);
        let p = project("mut101_decorated_writer", &source);
        let read = line_of(&source, "return bag.size");
        assert_eq!(
            tiers(&p),
            [
                report("MUT101", method_line + offset, exact),
                report("MUT111", read, exact)
            ],
            "{source}"
        );
    }
}

/// A cached property's entry removed in a `try` whose handler takes the error of an absent entry,
/// before the write: the handler runs only when the removal raised, that is when the instance
/// held no value, so no path leaves one behind, also through `contextlib.suppress` and a removal
/// from `self.__dict__`. An exception from code before the removal (a conversion, a `raise`, a
/// call) brings the value the getter computed before to the handler, and the write after it
/// stays reported. A store after the removal has not run when the removal raised. A read after
/// such a removal runs the getter.
const REMOVED_IN_A_TRY: &str = r#"import contextlib
from functools import cached_property


class Settings:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def by_del(self, path):
        try:
            del self.config
        except AttributeError:
            pass
        self.path = path

    def by_tuple(self, path):
        try:
            del self.config
        except (AttributeError, KeyError):
            pass
        self.path = path

    def by_suppress(self, path):
        with contextlib.suppress(AttributeError):
            del self.config
        self.path = path

    def by_item(self, path):
        try:
            del self.__dict__["config"]
        except KeyError:
            pass
        self.path = path

    def by_pop(self, path):
        try:
            self.__dict__.pop("config")
        except KeyError:
            pass
        self.path = path

    def checked_first(self, path):
        try:
            depth = int(path) + 1
            del self.config
        except (AttributeError, ValueError):
            depth = 0
        self.path = path
        return depth

    def raised_first(self, path):
        try:
            if not path:
                raise ValueError(path)
            del self.config
        except (AttributeError, ValueError):
            pass
        self.path = path

    def reload(self):
        try:
            del self.config
        except AttributeError:
            pass
        return self.config

    def close(self):
        print(self.path)

    def closed_first(self, path):
        try:
            self.close()
            del self.config
        except Exception:
            pass
        self.path = path

    def swap(self, path, value):
        try:
            del self.config
            self.__dict__["config"] = value
        except AttributeError:
            self.path = path
"#;

#[test]
fn a_handler_entered_when_the_removal_raised_holds_no_value() {
    let p = project("mut101_removed_in_a_try", REMOVED_IN_A_TRY);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 52, false),
            report("MUT101", 62, false),
            report("MUT101", 80, false),
        ]
    );
}

/// `self` calls of methods that remove a cached property's entry: one that removes it whenever
/// it returns (by `pop`, `clear`, a `try` around `del` or around `del self.__dict__[k]`, or
/// through another such call, in every override it may run) covers the write before it and
/// after it. One that removes it on some paths only (`if force:`, after an early return, a
/// `clear()` under a condition) leaves the write reported, and a write after it is reported as
/// one after `if force:` written inline is. A read after it may find the value from before, and
/// one after a call that always removes it runs the getter.
const REMOVED_BY_CALLS: &str = r#"from functools import cached_property


class Settings:
    def __init__(self, path):
        self.path = path
        self.ready = False

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def maybe_clear(self, force):
        if force:
            self.__dict__.pop("config", None)

    def reset(self):
        self.__dict__.pop("config", None)

    def reset_all(self):
        self.__dict__.clear()

    def forget(self):
        try:
            del self.config
        except AttributeError:
            pass

    def refresh(self):
        self.reset()

    def reset_ready(self):
        if not self.ready:
            return
        del self.config

    def set_maybe(self, path):
        self.path = path
        self.maybe_clear(False)

    def set_reset(self, path):
        self.path = path
        self.reset()

    def set_all(self, path):
        self.path = path
        self.reset_all()

    def set_forget(self, path):
        self.path = path
        self.forget()

    def set_refresh(self, path):
        self.path = path
        self.refresh()

    def set_ready(self, path):
        self.path = path
        self.reset_ready()


class Viewer:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def maybe_clear(self, force):
        if force:
            self.__dict__.pop("config", None)

    def reset(self):
        self.__dict__.pop("config", None)

    def set_after(self, path, force):
        self.maybe_clear(force)
        self.path = path

    def show(self, force):
        self.__dict__.pop("other", None)
        self.maybe_clear(force)
        return self.config

    def show_reset(self):
        self.__dict__.pop("other", None)
        self.reset()
        return self.config


class Quiet(Settings):
    def reset(self):
        self.__dict__.clear()


class Helpers:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def forget_item(self):
        try:
            del self.__dict__["config"]
        except KeyError:
            pass

    def maybe_all(self, force):
        if force:
            self.__dict__.clear()

    def after_forget(self, path):
        self.forget_item()
        self.path = path

    def set_forget(self, path):
        self.path = path
        self.forget_item()

    def set_maybe_all(self, path):
        self.path = path
        self.maybe_all(False)
"#;

#[test]
fn a_self_call_covers_a_write_only_when_it_removes_the_entry_on_every_return() {
    let p = project("mut101_removed_by_calls", REMOVED_BY_CALLS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 38, false),
            report("MUT101", 58, false),
            report("MUT101", 79, true),
            report("MUT111", 84, true),
            report("MUT101", 124, false),
        ]
    );
}

/// The other covers that read a method's removal: a private helper whose every caller removes the
/// entry whenever it returns, and a subclass's method that does after calling the writer through
/// `super()`. A removal under a condition covers neither.
const REMOVED_AFTER_THE_WRITER: &str = r#"from functools import cached_property


class Base:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def set_path(self, path):
        self.path = path


class Maybe(Base):
    def set_path(self, path):
        super().set_path(path)
        if path:
            del self.config

    def show(self):
        return self.config


class Always(Base):
    def set_path(self, path):
        super().set_path(path)
        del self.config

    def show(self):
        return self.config


class Callers:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def _set(self, path):
        self.path = path

    def update(self, path, force):
        self._set(path)
        if force:
            del self.config


class AllCallers:
    def __init__(self, path):
        self.path = path

    @cached_property
    def config(self):
        return "loaded:" + self.path

    def _set(self, path):
        self.path = path

    def update(self, path):
        self._set(path)
        del self.config
"#;

#[test]
fn a_caller_or_an_override_covers_a_write_only_when_it_removes_the_entry_on_every_return() {
    let p = project("mut101_removed_after_the_writer", REMOVED_AFTER_THE_WRITER);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 13, false),
            report("MUT111", 23, false),
            report("MUT101", 44, false),
        ]
    );
}

/// Reads of a cached property after a `self` call that removes its entry: a call that removes it
/// whenever it returns, also through another `self` call, makes the read compute the value again,
/// as the removal written in the reader does, so the read is not reported (a property read
/// between them changes nothing). One that removes it on some paths only (`maybe_reset`) keeps
/// the read reported, and so does one whose code heki cannot see (a decorated `reset`),
/// heuristic as heki cannot tell whether the call returns holding the value, while `MUT101` takes
/// that call as an invalidation of a write before it (`rename`). A second read after a call that may change what the getter reads
/// may return the value the first one computed, which the call made stale: heuristic.
const READ_AFTER_REMOVING_CALLS: &str = r#"from functools import cached_property


def logged(method):
    def wrapper(self):
        print("reset")
        return method(self)

    return wrapper


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    @property
    def label(self):
        return "config:" + self.path

    def set_path(self, path):
        self.path = path

    def reset(self):
        self.__dict__.pop("data", None)

    def reset_all(self):
        self.reset()

    def maybe_reset(self, force):
        if force:
            self.__dict__.pop("data", None)

    def fresh(self):
        self.reset()
        return self.data

    def fresh_nested(self):
        self.reset_all()
        return self.data

    def labelled(self):
        self.reset()
        return self.label + self.data

    def maybe_fresh(self, force):
        self.maybe_reset(force)
        return self.data

    def read_again(self):
        self.reset()
        first = self.data
        self.set_path("other")
        return first + self.data


class Logged:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    @logged
    def reset(self):
        self.__dict__.pop("data", None)

    def rename(self, path):
        self.path = path
        self.reset()

    def fresh(self):
        self.reset()
        return self.data
"#;

#[test]
fn a_call_that_removes_the_entry_whenever_it_returns_makes_the_read_after_it_fresh() {
    let p = project("mut111_removed_by_calls", READ_AFTER_REMOVING_CALLS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 26, true),
            report("MUT111", 52, true),
            report("MUT111", 58, false),
            report("MUT101", 71, true),
            report("MUT111", 83, false),
        ]
    );
}

/// A function the method hands its instance to (its first parameter) that removes the entry on
/// every path on which it returns removes it at the call: `invalidate(self)`, so the read after
/// `refresh` (`fresh`), a write before the call (`move`) and one in a handler entered after the
/// removal (`reload`) are not reported, nor are reads after `drop`, which removes the entry under
/// the name its parameter takes (its default, or the name the call passes), or after
/// `drop_given`, whose test for `None` the instance never passes. A function that keeps the
/// entry (`show`) or removes another one (`drop(self, "size")`) leaves the value from before:
/// those reads stay exact. One that removes it on some paths only (`drop_if`, whose paths turn on
/// what the call passes) or raises before its removal (`reopen`), and a name heki cannot read
/// (`drop(self, name)`), leave it open: those reads are heuristic. A `self` method removing the
/// entry under the name it is passed (`_forget`) decides the reads after its calls the same way.
const HANDED_REMOVALS: &str = r#"from functools import cached_property


def invalidate(obj):
    obj.__dict__.pop("data", None)


def show(obj):
    print(obj.path)


def reread(obj):
    obj.__dict__.pop("data", None)
    with open(obj.path) as f:
        obj.raw = f.read()


def reopen(obj):
    with open(obj.path) as f:
        obj.raw = f.read()
    obj.__dict__.pop("data", None)


def drop(obj, name="data"):
    if name in obj.__dict__:
        del obj.__dict__[name]


def drop_if(obj, force):
    if force:
        obj.__dict__.pop("data", None)


def drop_given(obj: "Config | None") -> None:
    if obj is None:
        return
    del obj.data


class Config:
    def __init__(self, path, limit=0):
        self.path = path
        self.limit = limit

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    @cached_property
    def size(self):
        return self.limit * 2

    def set_path(self, path):
        self.path = path

    def refresh(self, path):
        if path is None:
            invalidate(self)
        else:
            self.path = path
            self.__dict__.pop("data", None)

    def fresh(self, path=None):
        self.refresh(path)
        return self.data

    def shown(self, path):
        if path is None:
            show(self)
        else:
            self.path = path
            self.__dict__.pop("data", None)

    def stale(self, path=None):
        self.shown(path)
        return self.data

    def move(self, path, force):
        if force:
            self.__dict__.pop("data", None)
        self.path = path
        invalidate(self)

    def move_shown(self, path, force):
        if force:
            self.__dict__.pop("data", None)
        self.path = path
        show(self)

    def reload(self, path=None):
        if path is not None:
            self.path = path
            self.__dict__.pop("data", None)
            return
        try:
            reread(self)
        except OSError:
            self.path = "default"

    def reset(self):
        drop(obj=self)

    def after_reset(self):
        self.reset()
        return self.data

    def by_name(self):
        drop(self, "data")
        return self.data

    def by_other_name(self):
        drop(self, "size")
        return self.data

    def by_unread_name(self, name):
        drop(self, name)
        return self.data

    def maybe(self, force):
        drop_if(self, force)
        return self.data

    def late(self):
        try:
            reopen(self)
        except OSError:
            return self.data
        return self.data

    def given(self):
        drop_given(self)
        return self.data

    def _forget(self, name):
        self.__dict__.pop(name, None)

    def forgotten(self):
        self._forget("data")
        return self.data

    def forgot_other(self):
        self._forget("size")
        return self.data
"#;

#[test]
fn a_function_handed_the_instance_removes_the_entry_as_its_paths_do() {
    let p = project("mut111_handed_removals", HANDED_REMOVALS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 55, true),
            report("MUT111", 77, true),
            report("MUT101", 88, false),
            report("MUT111", 114, true),
            report("MUT111", 118, false),
            report("MUT111", 122, false),
            report("MUT111", 128, false),
            report("MUT111", 144, true),
        ]
    );
}

/// A method that removes the entry itself on one branch and hands the instance to a function
/// that removes it on some paths only on the other (`Matched.refresh`, under `match`) may leave
/// the value from before, and no caller takes its call for an invalidation: the write before the
/// call in `update` and the read after it stay reported, heuristic, the private writer `_set`
/// its callers do not cover stays reported, exact, and so does the write in the handler of the
/// private `_reload`, heuristic, where `load_first` may raise before its removal.
const MATCHED: &str = r#"from functools import cached_property


def drop_forced(obj, *, force=False):
    if force:
        obj.__dict__.pop("data", None)


def load_first(obj):
    with open(obj.path) as f:
        obj.raw = f.read()
    obj.__dict__.pop("data", None)


class Matched:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return self.path.upper()

    def refresh(self, force=False):
        match self.path:
            case None:
                self.__dict__.pop("data", None)
            case _:
                drop_forced(self, force=force)

    def update(self, path, force=False):
        self.path = path
        self.refresh(force)
        return self.data

    def _set(self, path):
        self.path = path

    def rename(self, path, force=False):
        self._set(path)
        self.refresh(force)

    def _reload(self, path=None):
        if path is not None:
            self.path = path
            self.__dict__.pop("data", None)
            return
        try:
            load_first(self)
        except OSError:
            self.path = "default"

    def reload(self):
        self._reload()
"#;

#[test]
fn a_method_handing_the_instance_on_one_branch_may_leave_the_value_from_before() {
    let p = project("mut111_handed_removal_matched", MATCHED);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 31, false),
            report("MUT111", 33, false),
            report("MUT101", 36, true),
            report("MUT101", 50, false),
        ]
    );
}

/// The same through a function of another module, with the name as its default: the read after
/// `reset` is not reported, and the read after the call naming another entry is.
#[test]
fn a_function_of_another_module_handed_the_instance_removes_the_entry() {
    let p = Project::new("mut111_handed_removal_module");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write(
            "pkg/cache.py",
            "def drop_cached(obj, name=\"data\"):\n    if name in obj.__dict__:\n        del obj.__dict__[name]\n",
        )
        .write(
            "pkg/config.py",
            r#"from functools import cached_property

from pkg.cache import drop_cached


class Config:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    def set_raw(self, raw):
        self.raw = raw

    def reset(self):
        drop_cached(self)

    def read(self):
        self.reset()
        return self.data

    def read_other(self):
        drop_cached(self, "other")
        return self.data
"#,
        );
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/config.py:15:9: MUT101 [error] `Config.set_raw` rebinds `self.raw`, read by `@cached_property` `data`, without invalidating it",
            "pkg/config.py:26:16: MUT111 [error] `Config.read_other` reads `data`, which `Config.set_raw` can leave stale",
        ],
        "{stdout}"
    );
}

/// A function that removes the entry under its parameter's name and then reads the attribute
/// under it (`getattr(obj, name)`) computes the value again: a write after the call leaves it
/// stale, as after a read in the method itself, and a write before it is covered.
const REMOVED_AND_READ: &str = r#"from functools import cached_property


def refresh(obj, name="data"):
    obj.__dict__.pop(name, None)
    return getattr(obj, name)


class Config:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    def _reload(self, name):
        self.__dict__.pop(name, None)
        return getattr(self, name)

    def set_refreshed(self, raw):
        refresh(self)
        self.raw = raw

    def set_reloaded(self, raw):
        self._reload("data")
        self.raw = raw

    def set_dropped(self, raw):
        self.raw = raw
        refresh(self)
"#;

#[test]
fn a_function_that_removes_the_entry_by_name_and_reads_it_again_leaves_a_value() {
    let p = project("mut101_handed_removal_read_again", REMOVED_AND_READ);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 23, true), report("MUT101", 27, true)]
    );
}

/// A function that hands the instance on to one that removes the entry passes the removal on:
/// the reads after `apply` and `forget` are not reported. Handing it on with another name, or on
/// some paths only, leaves the read reported, exact and heuristic.
const FORWARDED: &str = r#"from functools import cached_property


def refresh(obj, name="data"):
    obj.__dict__.pop(name, None)
    return getattr(obj, name)


def drop(obj, name="data"):
    obj.__dict__.pop(name, None)


def apply(obj):
    refresh(obj)


def forget(obj):
    drop(obj)


def forget_other(obj):
    drop(obj, "other")


def forget_maybe(obj, flag):
    if flag:
        drop(obj)


class Config:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    def update(self, raw):
        self.raw = raw

    def read(self):
        apply(self)
        return self.data

    def read_forgot(self):
        forget(self)
        return self.data

    def read_other(self):
        forget_other(self)
        return self.data

    def read_maybe(self, flag):
        forget_maybe(self, flag)
        return self.data
"#;

#[test]
fn a_function_handing_the_instance_on_removes_the_entry_its_callee_removes() {
    let p = project("mut111_handed_removal_forwarded", FORWARDED);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 39, true),
            report("MUT111", 51, true),
            report("MUT111", 55, false),
        ]
    );
}

/// A function handed the instance that removes the entry and then raises (`read_text` of a
/// missing file) leaves no value to a handler of the method that called it through a `self`
/// call: the read in `refresh`'s handler is not reported.
const RAISED_AFTER_THE_REMOVAL: &str = r#"from functools import cached_property

def reset(obj):
    obj.__dict__.pop("data", None)
    obj.raw = obj.path.read_text()

class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return self.path.name

    def change(self, path):
        self.path = path

    def refresh(self):
        try:
            self.reload()
        except FileNotFoundError:
            return self.data

    def reload(self):
        reset(self)
"#;

#[test]
fn a_function_handed_the_instance_that_raises_after_its_removal_leaves_no_value() {
    let p = project(
        "mut111_handed_removal_raised_after",
        RAISED_AFTER_THE_REMOVAL,
    );
    assert_eq!(tiers(&p), vec![report("MUT101", 16, true)]);
}

/// A function that removes the entry under its parameter's name and, later, under its own name
/// (`refresh(self, "summary")`): each spelling is followed on its own, and the value the
/// `getattr` computes in between is gone again after the call. The write after it is reported
/// for `summary` as heuristic, and for `data`, which the call does not remove, as exact. The same
/// with the name the method passes on from its own parameter (`recount(self, key)`): the value
/// read under the literal name may be the one the removal under the parameter's name drops, so
/// the write after it is heuristic for both entries.
const TWO_SPELLINGS: &str = r#"from functools import cached_property


def refresh(obj, name="data"):
    obj.__dict__.pop(name, None)
    value = getattr(obj, name)
    obj.__dict__.pop("summary", None)
    return value


class Report:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    @cached_property
    def summary(self):
        return str(self.raw)

    def reload_summary(self, raw):
        refresh(self, "summary")
        self.raw = raw

    def reload_data(self, raw):
        refresh(self)
        self.raw = raw

    def read_summary(self):
        refresh(self, "summary")
        return self.summary

    def reload(self, raw, key="summary"):
        recount(self, key)
        self.raw = raw


def recount(obj, name):
    obj.__dict__.pop("summary", None)
    value = obj.summary
    obj.__dict__.pop(name, None)
    return value
"#;

#[test]
fn an_entry_removed_under_two_spellings_is_open_after_the_call() {
    let p = project("mut111_handed_removal_two_spellings", TWO_SPELLINGS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 25, true),
            report("MUT101", 25, false),
            report("MUT101", 29, true),
            report("MUT111", 33, false),
            report("MUT101", 37, false),
            report("MUT101", 37, false),
        ]
    );
}

/// Two parameters naming the same entry (`self._invalidate("summary")` with
/// `dependent="summary"`) are two spellings too: the path that skips the second removal is one
/// the first already took, so the read after the call is heuristic, through a `self` call and
/// through a function handed the instance alike. A function whose every spelling leaves the
/// entry absent (`clear_both(self, "summary")`) removes it: the read after it is not reported.
const TWO_PARAMETERS: &str = r#"from functools import cached_property


def drop_both(obj, name, dependent="summary"):
    obj.__dict__.pop(name, None)
    if dependent != name:
        obj.__dict__.pop(dependent, None)


class Report:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def summary(self):
        return str(self.raw)

    def update(self, raw):
        self.raw = raw

    def _invalidate(self, name, dependent="summary"):
        self.__dict__.pop(name, None)
        if dependent != name:
            self.__dict__.pop(dependent, None)

    def refresh(self):
        self._invalidate("summary")
        return self.summary

    def refresh_handed(self):
        drop_both(self, "summary")
        return self.summary

    def update_handed(self, raw):
        drop_both(self, "summary")
        self.raw = raw

    def read_cleared(self):
        clear_both(self, "summary")
        return self.summary


def clear_both(obj, name):
    obj.__dict__.pop(name, None)
    obj.__dict__.pop("summary", None)
"#;

#[test]
fn two_parameters_naming_the_entry_leave_it_open_after_the_call() {
    let p = project("mut111_handed_removal_two_parameters", TWO_PARAMETERS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 19, true),
            report("MUT111", 28, false),
            report("MUT111", 32, false),
            report("MUT101", 36, false),
        ]
    );
}

/// A function that removes the entry only under `if obj is not None:` removes it at a call
/// handing it the instance, which is never `None`: the read and the write after the call are
/// not reported.
const NOT_NONE: &str = r#"from functools import cached_property


def forget(obj):
    if obj is not None:
        obj.__dict__.pop("data", None)


class Config:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    def update(self, raw):
        self.raw = raw

    def read(self):
        forget(self)
        return self.data

    def set_raw(self, raw):
        forget(self)
        self.raw = raw
"#;

#[test]
fn a_removal_under_a_test_that_the_instance_is_not_none_removes_the_entry() {
    let p = project("mut111_handed_removal_not_none", NOT_NONE);
    assert_eq!(tiers(&p), vec![report("MUT101", 18, true)]);
}

/// A method that removes the entry under its parameter's name after `self` calls
/// (`self.reset()`, which removes another entry, and `self.note()`, which removes none): the
/// calls may not remove the entry the caller names, as it passes the name, and the removal
/// after them leaves it absent. The reads after `self._forget("summary")` are not reported.
const NAMED_AFTER_CALLS: &str = r#"from functools import cached_property


class Report:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    @cached_property
    def summary(self):
        return str(self.raw)

    def update(self, raw):
        self.raw = raw

    def reset(self):
        self.__dict__.pop("data", None)

    def note(self):
        return self.raw

    def _forget(self, name):
        self.reset()
        self.note()
        self.__dict__.pop(name, None)

    def read_summary(self):
        self._forget("summary")
        return self.summary

    def read_data(self):
        self._forget("summary")
        return self.data
"#;

#[test]
fn a_removal_by_the_parameter_s_name_after_self_calls_removes_the_entry() {
    let p = project("mut111_handed_removal_named_after_calls", NAMED_AFTER_CALLS);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 17, true), report("MUT101", 17, true)]
    );
}

/// Definitions of one function under `if` and `else` with other literal defaults: a call
/// leaving the argument out may remove either entry, and the read after it is heuristic. A call
/// passing the name removes it under both.
const DEFAULTS_BY_DEFINITION: &str = r#"import os
from functools import cached_property

if os.environ.get("RELOAD_DATA"):
    def refresh(obj, name="data"):
        obj.__dict__.pop(name, None)
else:
    def refresh(obj, name="path"):
        obj.__dict__.pop(name, None)


class Config:
    def __init__(self, raw):
        self.raw = raw

    @cached_property
    def data(self):
        return int(self.raw)

    def set_raw(self, raw):
        self.raw = raw

    def reload(self):
        refresh(self)
        return self.data

    def reload_data(self):
        refresh(self, "data")
        return self.data
"#;

#[test]
fn definitions_with_other_defaults_leave_the_entry_a_call_removes_open() {
    let p = project("mut111_handed_removal_defaults", DEFAULTS_BY_DEFINITION);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 21, true), report("MUT111", 25, false)]
    );
}

/// A deletion of the entry under a test that finds it there, `"data" in self.__dict__` or `in
/// vars(self)` (or an early return where `not in` finds it missing), invalidates the property on
/// every path: where the test fails no value is cached. `delattr` and `object.__delattr__` with
/// a constant name delete it as `del` does, in the writer or in a helper it calls, and a read
/// after them computes the value again. A test of another name, or of another attribute, leaves
/// the write reported, and a plain read stays reported.
const GUARDED_DELETIONS: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path):
        self.path = path
        self.loaded = False

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path
        if "data" in self.__dict__:
            del self.data

    def set_path_vars(self, path):
        self.path = path
        if "data" in vars(self):
            delattr(self, "data")

    def set_path_delattr(self, path):
        self.path = path
        delattr(self, "data")

    def set_path_object(self, path):
        self.path = path
        object.__delattr__(self, "data")

    def set_path_early(self, path):
        self.path = path
        if "data" not in self.__dict__:
            return
        del self.data

    def _drop(self):
        if "data" in self.__dict__:
            delattr(self, "data")

    def set_path_helper(self, path):
        self.path = path
        self._drop()

    def forget(self, name):
        if name in self.__dict__ and name != "path":
            delattr(self, name)

    def set_path_loaded(self, path):
        self.path = path
        if self.loaded:
            delattr(self, "data")

    def set_path_other(self, path):
        self.path = path
        if "path" in self.__dict__:
            del self.data

    def fresh(self):
        if "data" in self.__dict__:
            del self.data
        return self.data

    def fresh_helper(self):
        self._drop()
        return self.data

    def show(self):
        return self.data
"#;

#[test]
fn a_deletion_guarded_by_the_entry_or_spelled_as_delattr_invalidates() {
    let p = project("mut101_guarded_deletions", GUARDED_DELETIONS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 51, false),
            report("MUT101", 56, false),
            report("MUT111", 70, false),
        ]
    );
}

/// A helper that calls `reset()` only where a test finds another name's entry: where the test
/// fails the property's entry may still be held, so the write before the helper stays reported
/// and so does the read after it. Each name a method removes through its calls is decided on its
/// own, not by what the edge says of the other name.
const GUARD_ON_ANOTHER_NAME: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path):
        self.path = path
        self.count = 0

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def reset(self):
        self.__dict__.pop("data", None)

    def maybe_reset(self):
        self.count += 1
        if "other" in self.__dict__:
            self.reset()

    def rename(self, path):
        self.path = path
        self.maybe_reset()

    def fresh(self):
        self.maybe_reset()
        return self.data
"#;

#[test]
fn a_guard_on_another_name_leaves_the_entry_a_call_removes_held() {
    let p = project("mut101_guard_on_another_name", GUARD_ON_ANOTHER_NAME);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 15, true),
            report("MUT101", 26, false),
            report("MUT111", 31, true),
        ]
    );
}

/// A `self` call of a helper whose own call heki cannot follow (a decorator may replace the method
/// it calls) may leave the entry held: the read after it stays reported, heuristic, as after a
/// direct call of the decorated method. A helper whose calls each remove the entry, or one that
/// removes it after the call heki cannot follow, leaves no value for the read.
const OPEN_THROUGH_HELPERS: &str = r#"import functools
from functools import cached_property


def logged(fn):
    @functools.wraps(fn)
    def inner(*args, **kwargs):
        return fn(*args, **kwargs)
    return inner


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    @logged
    def reset(self):
        self.__dict__.pop("data", None)

    def reset_all(self):
        self.reset()

    def fresh(self):
        self.reset_all()
        return self.data

    def clear(self):
        self.__dict__.pop("data", None)

    def clear_all(self):
        self.clear()

    def fresh_plain(self):
        self.clear_all()
        return self.data

    def reset_and_clear(self):
        self.reset()
        self.clear()

    def fresh_cleared(self):
        self.reset_and_clear()
        return self.data
"#;

#[test]
fn a_helper_calling_a_method_heki_cannot_follow_may_leave_the_entry() {
    let p = project("mut111_open_through_helpers", OPEN_THROUGH_HELPERS);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 22, true), report("MUT111", 33, false)]
    );
}

/// A method that removes the entry and reads the property again (`refresh`) returns holding the
/// value it computed: a read right after the call gets that value, and a write after the call
/// (in the caller, or through a writer it calls) leaves it stale. A write before the call is
/// covered, as the value is computed after it.
const COMPUTED_AGAIN_BY_CALLS: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def refresh(self):
        self.__dict__.pop("data", None)
        return self.data

    def moved(self, path):
        self.refresh()
        self.set_path(path)
        return self.data

    def fresh(self):
        self.refresh()
        return self.data

    def moved_then_refreshed(self, path):
        self.refresh()
        self.set_path(path)
        self.refresh()
        return self.data

    def rebase(self, path):
        self.refresh()
        self.path = path

    def rebase_covered(self, path):
        self.path = path
        self.refresh()

    def reload_all(self):
        self.__dict__.clear()
        return self.data

    def moved_all(self, path):
        self.reload_all()
        self.set_path(path)
        return self.data
"#;

#[test]
fn a_call_that_computes_the_value_again_leaves_it_to_a_later_write() {
    let p = project("mut111_computed_again_by_calls", COMPUTED_AGAIN_BY_CALLS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 14, true),
            report("MUT111", 23, false),
            report("MUT101", 37, true),
            report("MUT111", 50, false),
        ]
    );
}

/// A private helper that reads the property and rebinds the path it came from is not covered by
/// a caller that calls it holding a value the caller computed again after its removal: the value
/// stays stale to the caller's return, and so for a reader calling that caller. A caller that
/// removes the entry after calling the helper covers it, whatever it writes after its own read.
const CALLED_HOLDING_A_COMPUTED_VALUE: &str = r#"from functools import cached_property


class Settings:
    def __init__(self, path):
        self.path = path
        self.loaded = False

    @cached_property
    def config(self):
        with open(self.path) as f:
            return f.read()

    def _apply_overrides(self):
        if "override" in self.config:
            self.path = self.path + ".override"

    def reload(self):
        self.__dict__.pop("config", None)
        first = self.config
        self._apply_overrides()
        return first, self.config

    def current(self):
        self.reload()
        return self.config

    def _load(self, path):
        self.path = path

    def switch(self, path):
        self._load(path)
        self.__dict__.pop("config", None)
        self.config
        self.loaded = True
"#;

#[test]
fn a_caller_holding_a_value_it_computed_again_does_not_cover_its_helper() {
    let p = project(
        "mut111_called_holding_computed",
        CALLED_HOLDING_A_COMPUTED_VALUE,
    );
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT111", 15, true),
            report("MUT101", 16, true),
            report("MUT111", 22, false),
            report("MUT111", 26, false),
        ]
    );
}

/// A method that removes the entry and stores a value under its name (`refill`), or may store
/// one through an `update` with keys heki cannot list (`merge`), returns holding a value no
/// getter computed: a write after the call, or a read after it and a write, is reported,
/// heuristic.
const STORED_AGAIN_BY_CALLS: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def refill(self, value):
        self.__dict__.pop("data", None)
        self.__dict__["data"] = value
        return self.data

    def rebase_refilled(self, path, value):
        self.refill(value)
        self.path = path

    def merge(self, other):
        self.__dict__.pop("data", None)
        self.__dict__.update(other)

    def moved_merged(self, path, other):
        self.merge(other)
        self.set_path(path)
        return self.data
"#;

#[test]
fn a_call_that_stores_a_value_again_leaves_heuristic_reports() {
    let p = project("mut111_stored_again_by_calls", STORED_AGAIN_BY_CALLS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 14, true),
            report("MUT111", 19, false),
            report("MUT101", 23, false),
            report("MUT111", 32, false),
        ]
    );
}

/// A value a `self` call may store under the property's name, through another method's store in
/// the namespace (`Seeded.seed` after `refresh` removed the entry, `Primed.seed` alone), or a
/// store the writer makes itself (`Set`): the write after it may find that value, which no getter
/// computed, and so may a read after the call (`Seeded.view`).
const STORED_BY_OTHER_METHODS: &str = r#"from functools import cached_property


class Seeded:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, value):
        self.refresh(value)
        self.path = path

    def show(self):
        return self.data

    def refresh(self, value):
        self.__dict__.pop("data", None)
        if value is None:
            return self.data
        self.seed(value)

    def seed(self, value):
        self.__dict__["data"] = value

    def view(self, value):
        self.refresh(value)
        return self.data


class Primed:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, value):
        self.seed(value)
        self.path = path

    def show(self):
        return self.data

    def seed(self, value):
        self.__dict__["data"] = value


class Set:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, value):
        self.__dict__["data"] = value
        self.path = path

    def show(self):
        return self.data
"#;

#[test]
fn a_value_another_method_stores_leaves_heuristic_reports() {
    let p = project("mut101_stored_by_other_methods", STORED_BY_OTHER_METHODS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 14, false),
            report("MUT111", 17, false),
            report("MUT111", 30, false),
            report("MUT101", 43, false),
            report("MUT111", 46, false),
            report("MUT101", 62, false),
            report("MUT111", 65, false),
        ]
    );
}

/// A `self` call that may store a value under the property's name through an attribute store:
/// a base class's helper rebinding the attribute (`Inherited`), `setattr` under the names of a
/// mapping (`Applied`), and a new namespace (`Loaded`).
const STORED_BY_ATTRIBUTE_STORES: &str = r#"from functools import cached_property


class Seeding:
    def seed(self, value):
        self.data = value


class Inherited(Seeding):
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, value):
        self.refresh(value)
        self.path = path

    def show(self):
        return self.data

    def refresh(self, value):
        self.__dict__.pop("data", None)
        if value is None:
            return self.data
        self.seed(value)


class Applied:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, values):
        self.refresh(values)
        self.path = path

    def show(self):
        return self.data

    def refresh(self, values):
        self.__dict__.pop("data", None)
        if not values:
            return self.data
        self.apply(values)

    def apply(self, values):
        for name, value in values.items():
            setattr(self, name, value)


class Loaded:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, state):
        self.refresh(state)
        self.path = path

    def show(self):
        return self.data

    def refresh(self, state):
        self.__dict__.pop("data", None)
        if state is None:
            return self.data
        self.load(state)

    def load(self, state):
        self.__dict__ = dict(state)
"#;

#[test]
fn a_value_a_call_stores_as_an_attribute_leaves_heuristic_reports() {
    let p = project(
        "mut101_stored_by_attribute_stores",
        STORED_BY_ATTRIBUTE_STORES,
    );
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 19, false),
            report("MUT111", 22, false),
            report("MUT101", 41, false),
            report("MUT111", 44, false),
            report("MUT101", 67, false),
            report("MUT111", 70, false),
        ]
    );
}

/// A `self` call that may restore the namespace: `clear()` and `update(state)` with keys heki
/// cannot list (`Restored.restore`), and a loop removing named entries that stores some back
/// (`Reloaded.reload`).
const RESTORED_BY_CALLS: &str = r#"from functools import cached_property


class Restored:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, state):
        self.restore(state)
        self.path = path

    def show(self):
        return self.data

    def restore(self, state):
        if state:
            self.__dict__.clear()
            self.__dict__.update(state)


class Reloaded:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, state):
        self.reload(state)
        self.path = path

    def show(self):
        return self.data

    def reload(self, state):
        for name in ("data", "schema"):
            self.__dict__.pop(name, None)
            if name in state:
                self.__dict__[name] = state[name]
        return self.data
"#;

#[test]
fn a_call_that_may_restore_the_namespace_leaves_heuristic_reports() {
    let p = project("mut101_restored_by_calls", RESTORED_BY_CALLS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 14, false),
            report("MUT111", 17, false),
            report("MUT101", 35, false),
            report("MUT111", 38, false),
            report("MUT111", 45, false),
        ]
    );
}

/// The same `refresh` whose other path calls a helper that only removes the entry: what it may
/// hold after the call is the value it computed, which the write leaves stale, and a read right
/// after the call gets that value (`view`).
const DROPPED_BY_CALLS: &str = r#"from functools import cached_property


class Dropped:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return "loaded:" + self.path

    def replace(self, path, value):
        self.refresh(value)
        self.path = path

    def show(self):
        return self.data

    def refresh(self, value):
        self.__dict__.pop("data", None)
        if value is None:
            return self.data
        self.drop()

    def drop(self):
        self.__dict__.pop("data", None)

    def view(self, value):
        self.refresh(value)
        return self.data
"#;

#[test]
fn a_call_whose_helper_only_removes_keeps_the_reports_exact() {
    let p = project("mut101_dropped_by_calls", DROPPED_BY_CALLS);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 14, true), report("MUT111", 17, true)]
    );
}

/// `self` calls whose methods remove the entry on some paths only, each read after them reported
/// as a read after a direct call of such a method is: `reload` removes it under `if force:` and
/// then reads the property, which runs the getter where it removed the entry and returns the
/// value from before where it did not. `relabel` reads another cached property after the
/// removal, whose getter changes nothing the first one reads. `Pair.forget` deletes the entry of
/// `self` on one path and of another object on the other, which may be another instance.
const REMOVED_ON_SOME_PATHS: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path, name):
        self.path = path
        self.name = name

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    @cached_property
    def label(self):
        return "config:" + self.name

    def set_path(self, path):
        self.path = path

    def reload(self, force):
        if force:
            self.__dict__.pop("data", None)
        return self.data

    def view(self, force):
        self.reload(force)
        return self.data

    def relabel(self, force):
        if force:
            self.__dict__.pop("data", None)
        return self.label

    def labelled(self, force):
        self.relabel(force)
        return self.data


class Pair:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def forget(self, other):
        if other is None:
            del self.data
        else:
            del other.data

    def view(self, other):
        self.forget(other)
        return self.data
"#;

#[test]
fn reads_after_calls_that_remove_the_entry_on_some_paths_stay_reported() {
    let p = project("mut111_removed_on_some_paths", REMOVED_ON_SOME_PATHS);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 19, true),
            report("MUT111", 24, true),
            report("MUT111", 28, true),
            report("MUT111", 37, true),
            report("MUT101", 50, false),
            report("MUT111", 60, false),
        ]
    );
}

/// A `self` call in a `try` that raises before its method removes the entry brings the value from
/// before to the handler, and returns with it when the handler ends: the read after `reset` is
/// reported. A call that reads the property and then raises (`validate_and_clear`) may leave the
/// value it computed in the handler, where a write leaves it stale and a read gets it: both are
/// reported, heuristic. One whose method raises only after its removal (`Reloaded._reload`,
/// where reading the file fails) brings nothing to the handler: neither its write nor the read
/// after `_refresh` is reported. A call that unpacks its arguments may raise binding them before
/// its method runs (`Options.load`): the read in the handler is reported.
const RAISED_BEFORE_THE_REMOVAL: &str = r#"from functools import cached_property


class Loader:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def invalidate(self, path):
        if not path:
            raise ValueError("no path")
        self.__dict__.pop("data", None)

    def reset(self, path):
        try:
            self.invalidate(path)
        except ValueError:
            pass

    def view(self, path):
        self.reset(path)
        return self.data


class Checked:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def validate_and_clear(self):
        if self.data == "":
            raise ValueError("empty")
        del self.data

    def reload(self):
        self.__dict__.pop("data", None)
        try:
            self.validate_and_clear()
        except ValueError:
            self.path = "fallback"
            return self.data


class Reloaded:
    def __init__(self, path):
        self.path = path
        self.raw = "{}"

    @cached_property
    def data(self):
        return self.raw.strip()

    def set_raw(self, raw):
        self.raw = raw

    def _reload(self):
        self.__dict__.pop("data", None)
        self.raw = self.path.read_text()

    def _refresh(self):
        try:
            self._reload()
        except FileNotFoundError:
            self.raw = "{}"

    def value(self):
        self._refresh()
        return self.data


class Options:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def apply(self, *, path):
        self.__dict__.pop("data", None)
        self.path = path

    def load(self, options):
        try:
            self.apply(**options)
        except TypeError:
            return self.data
        return self.data
"#;

#[test]
fn a_call_that_raises_before_its_removal_brings_the_value_to_the_handler() {
    let p = project(
        "mut111_raised_before_the_removal",
        RAISED_BEFORE_THE_REMOVAL,
    );
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 14, true),
            report("MUT111", 29, true),
            report("MUT111", 42, false),
            report("MUT101", 51, false),
            report("MUT111", 52, false),
            report("MUT101", 65, true),
            report("MUT101", 92, true),
            report("MUT111", 102, true),
        ]
    );
}

/// An exception that leaves the entry as it was brings the value from before to the handler: a
/// getter of another property that raises before anything is removed (`load`, where a write in
/// the handler is exact, and `reset`, where the handler stores a value under the name first and
/// the write after it is heuristic), a definition of the method that only raises beside one that
/// removes the entry (`reload`, exact), and a decorator that may raise before the method runs
/// (`change`, heuristic: heki cannot tell where a call it cannot see raises). A getter that
/// raises after a removal before it (`load_fresh`) brings nothing to the handler, nor does the
/// getter of the property itself, which raises before it stores the value (`read_fresh`).
const RAISED_WITH_THE_ENTRY_KEPT: &str = r#"import sys
from functools import cached_property, wraps


def validate(method):
    @wraps(method)
    def wrapped(self, path):
        if not path:
            raise ValueError(path)
        return method(self, path)

    return wrapped


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        return self.path.upper()

    @property
    def default_path(self):
        with open("config.path") as f:
            return f.read().strip()

    def load(self):
        try:
            path = self.default_path
        except OSError:
            self.path = "fallback"
            return
        self.__dict__.pop("data", None)
        self.path = path

    def reset(self, force=False):
        if force:
            self.__dict__.pop("data", None)
        try:
            path = self.default_path
        except OSError:
            self.__dict__["data"] = "{}"
            path = "fallback.json"
        self.path = path

    if sys.platform == "win32":
        def refresh(self):
            raise NotImplementedError("no reload on Windows")
    else:
        def refresh(self):
            self.__dict__.pop("data", None)

    def reload(self):
        try:
            self.refresh()
        except NotImplementedError:
            self.path = "fallback"

    def load_fresh(self):
        self.__dict__.pop("data", None)
        try:
            path = self.default_path
        except OSError:
            self.path = "fallback"
            return
        self.path = path

    def read_fresh(self):
        self.__dict__.pop("data", None)
        try:
            return self.data
        except OSError:
            self.path = "fallback"
            return "{}"

    @validate
    def apply(self, path):
        self.__dict__.pop("data", None)
        self.path = path

    def change(self, path):
        try:
            self.apply(path)
        except ValueError:
            self.path = "default"
"#;

#[test]
fn a_raise_that_leaves_the_entry_as_it_was_brings_it_to_the_handler() {
    let p = project(
        "mut101_raised_with_the_entry_kept",
        RAISED_WITH_THE_ENTRY_KEPT,
    );
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 32, true),
            report("MUT101", 45, false),
            report("MUT101", 58, true),
            report("MUT101", 86, false),
        ]
    );
}

/// A method the class body defines under an `if`, once removing the entry and once doing
/// nothing: a call may run either, so the read after it may find the value from before. One
/// whose other definition only raises (`Strict`) removes the entry whenever a call returns, and
/// so does one whose other definition is a stub under `if TYPE_CHECKING:` (`Typed`), which no
/// call runs.
const REMOVED_BY_ONE_DEFINITION: &str = r#"import os
from functools import cached_property
from typing import TYPE_CHECKING


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def view(self):
        self.reset()
        return self.data

    if os.getenv("HOT_RELOAD"):
        def reset(self):
            self.__dict__.pop("data", None)
    else:
        def reset(self):
            pass


class Strict:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def view(self):
        self.reset()
        return self.data

    if os.getenv("HOT_RELOAD"):
        def reset(self):
            self.__dict__.pop("data", None)
    else:
        def reset(self):
            raise NotImplementedError("reload is off")


class Typed:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def view(self, path):
        self.reset(path=path)
        return self.data

    if TYPE_CHECKING:
        def reset(self, *, path: str) -> None: ...
    else:
        def reset(self, **options):
            self.__dict__.update(options)
            self.__dict__.pop("data", None)
"#;

#[test]
fn a_call_of_a_method_defined_twice_removes_the_entry_only_where_both_do() {
    let p = project(
        "mut111_removed_by_one_definition",
        REMOVED_BY_ONE_DEFINITION,
    );
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 16, true),
            report("MUT111", 20, true),
            report("MUT101", 40, true),
            report("MUT101", 64, true),
        ]
    );
}

/// `getattr(self, "data")` and `hasattr(self, "data")` run the getter where the entry is absent,
/// as `self.data` does, so neither is reported right after the removal. The method returns
/// holding the value it computed, which its write of an attribute the getter reads leaves stale:
/// the write is reported, and so is the read after the call, heuristic.
const READ_BY_NAME_AFTER_THE_REMOVAL: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def view(self, fallback):
        self.reset(fallback)
        return self.data

    def reset(self, fallback):
        self.__dict__.pop("data", None)
        value = getattr(self, "data")
        if not value:
            self.path = fallback
        return value

    def view_checked(self, fallback):
        self.reset_checked(fallback)
        return self.data

    def reset_checked(self, fallback):
        self.__dict__.pop("data", None)
        if not hasattr(self, "data"):
            self.path = fallback
"#;

#[test]
fn getattr_and_hasattr_compute_the_value_after_a_removal() {
    let p = project(
        "mut111_read_by_name_after_the_removal",
        READ_BY_NAME_AFTER_THE_REMOVAL,
    );
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT101", 14, true),
            report("MUT111", 18, false),
            report("MUT101", 24, true),
            report("MUT111", 29, false),
            report("MUT101", 34, true),
        ]
    );
}

/// A test of the entry that the branch takes later, after a read that computes it again
/// (`cached = "data" in self.__dict__`, then `self.data`), tells nothing of what the namespace
/// holds at the branch: the write before the branch is reported, heuristic, and so are the reads
/// it may leave stale. The same test at the branch (`replace`) finds the entry there, and the
/// write is covered.
const SAVED_MEMBERSHIP_TEST: &str = r#"from functools import cached_property


class Config:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def refresh(self, path):
        cached = "data" in self.__dict__
        old = self.data
        self.path = path
        if cached:
            del self.data
        return old

    def replace(self, path):
        old = self.data
        self.path = path
        if "data" in self.__dict__:
            del self.data
        return old
"#;

#[test]
fn a_membership_test_saved_before_a_read_counts_as_any_condition() {
    let p = project("mut101_saved_membership_test", SAVED_MEMBERSHIP_TEST);
    assert_eq!(
        tiers(&p),
        vec![
            report("MUT111", 15, false),
            report("MUT101", 16, false),
            report("MUT111", 22, false),
        ]
    );
}

/// A recursive helper that removes the entry where its recursion ends (`reset`) removes it
/// whenever it returns, so the read after the call computes the value again. One whose recursion
/// may end without the removal (`maybe_reset`, `depth == 0`) keeps the read reported.
const RECURSIVE_REMOVALS: &str = r#"from functools import cached_property


class Tree:
    def __init__(self, path):
        self.path = path

    @cached_property
    def data(self):
        with open(self.path) as f:
            return f.read()

    def set_path(self, path):
        self.path = path

    def reset(self, depth):
        if depth:
            self.reset(depth - 1)
        else:
            self.__dict__.pop("data", None)

    def view(self, depth):
        self.reset(depth)
        return self.data

    def maybe_reset(self, depth):
        if depth:
            self.maybe_reset(depth - 1)
        elif depth is None:
            self.__dict__.pop("data", None)

    def maybe_view(self, depth):
        self.maybe_reset(depth)
        return self.data
"#;

#[test]
fn a_recursive_helper_removes_the_entry_where_its_recursion_ends() {
    let p = project("mut111_recursive_removals", RECURSIVE_REMOVALS);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 14, true), report("MUT111", 34, true)]
    );
}

/// A method removing many cached entries under one test, the property's last: the walk of its
/// paths runs out of steps before it decides whether the method may return holding the
/// property's value, so the read after the call is reported, heuristic.
#[test]
fn a_read_after_a_call_heki_runs_out_of_steps_on_is_heuristic() {
    let mut source = String::from(
        "from functools import cached_property\n\n\nclass Config:\n    def __init__(self, path):\n        self.path = path\n\n    @cached_property\n    def data(self):\n        with open(self.path) as f:\n            return f.read()\n\n    def set_path(self, path):\n        self.path = path\n\n    def view(self, force):\n        self.reset(force)\n        return self.data\n\n    def reset(self, force):\n        if force:\n",
    );
    for i in 0..75 {
        source.push_str(&format!(
            "            self.__dict__.pop(\"field{i}\", None)\n"
        ));
    }
    source.push_str("            self.__dict__.pop(\"data\", None)\n");
    let p = project("mut111_removals_past_the_budget", &source);
    assert_eq!(
        tiers(&p),
        vec![report("MUT101", 14, true), report("MUT111", 18, false)]
    );
}
