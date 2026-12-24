//! `MUT111` (`cached-property-stale-read`) end to end: the functions reading a
//! `@cached_property` that a method of its class family can leave stale (a write `MUT101`
//! finds). The reads in a function's own body on `self`, on a parameter of the class in another
//! module, through `getattr` and `__dict__`, and in a property getter; which classes' instances
//! run a writer (subclasses, siblings, overrides, `super()`); the exclusions `MUT101` makes; the
//! opt-in selection, suppressions, and `heki rule`.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, qualname, target)` of every `MUT111` diagnostic.
fn reads(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "MUT111")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(path: &str, line: u64, qualname: &str, target: &str) -> (String, u64, String, String) {
    (path.into(), line, qualname.into(), target.into())
}

/// `dialect` goes stale when `parse_all` rebinds `raw`; `title` reads only what `__init__` sets,
/// and `set_flag` invalidates `strict` on every path.
const PARSER: &str = r#"from functools import cached_property


class Parser:
    def __init__(self, raw: dict[str, str], name: str) -> None:
        self.raw = raw
        self.name = name
        self.flags: dict[str, bool] = {}

    @cached_property
    def dialect(self) -> str:
        return self.raw.get("$schema", "")

    @cached_property
    def title(self) -> str:
        return self.name.title()

    @cached_property
    def strict(self) -> bool:
        return bool(self.flags)

    def parse_all(self, docs: list[dict[str, str]]) -> None:
        for doc in docs:
            self.raw = doc
            self.parse_one()

    def set_flag(self, key: str) -> None:
        self.flags[key] = True
        self.__dict__.pop("strict", None)

    def parse_one(self) -> bool:
        if self.dialect:
            return self.dialect == "draft-07"
        return False

    @property
    def is_draft(self) -> bool:
        return getattr(self, "dialect") == "draft"

    def computed(self) -> str | None:
        return self.__dict__.get("dialect")

    def label(self) -> str:
        return self.title + str(self.strict)

    def through_property(self) -> bool:
        return self.is_draft
"#;

const HELPERS: &str = r#"from pkg.parser import Parser


def dialect_of(parser: Parser) -> str:
    return parser.dialect


def title_of(parser: Parser) -> str:
    return parser.title


def through_helper(parser: Parser) -> str:
    return dialect_of(parser)
"#;

#[test]
fn mut111_reports_own_reads_on_self_and_on_objects_of_the_class() {
    let p = Project::new("mut111_reads");
    p.write("pkg/__init__.py", "")
        .write("pkg/parser.py", PARSER)
        .write("pkg/helpers.py", HELPERS);
    let diags = diagnostics(&p, &["--extend-select", "MUT111"]);
    let (parser, helpers) = ("pkg/parser.py", "pkg/helpers.py");
    // Reported once per function, at its first read: on `self`, in a property getter through
    // `getattr`, the cached value itself through `__dict__`, and on a parameter in another
    // module. Not reported: `title` (set only by `__init__`) and `strict` (invalidated on every
    // path), and the functions that read `dialect` only through the property or the helper.
    assert_eq!(
        reads(&diags),
        vec![
            d(helpers, 5, "dialect_of", "Parser.dialect"),
            d(parser, 32, "Parser.parse_one", "Parser.dialect"),
            d(parser, 38, "Parser.is_draft", "Parser.dialect"),
            d(parser, 41, "Parser.computed", "Parser.dialect"),
        ],
        "{diags:#?}"
    );
    let first = diags.iter().find(|d| d["rule_code"] == "MUT111").unwrap();
    assert_eq!(first["rule_slug"], "cached-property-stale-read");
    assert_eq!(
        first["message"],
        "`dialect_of` reads `dialect`, which `Parser.parse_all` can leave stale"
    );
    assert_eq!(
        first["help"],
        "invalidate it in `Parser.parse_all` after the change, compute it without caching, or read it only before `Parser.parse_all` runs"
    );
    assert!(first["fix"].is_null());
    let related = first["related"].as_array().unwrap();
    assert_eq!(related.len(), 1, "{related:#?}");
    assert_eq!(related[0]["path"], parser);
    assert_eq!(related[0]["line"], 24);
    assert_eq!(
        related[0]["message"],
        "`Parser.parse_all` changes `self.raw` without invalidating `dialect`"
    );
}

/// `Growing.grow` and `Loader.load` leave the totals stale; `ResettingLoader` replaces the
/// writer with one that invalidates, `CheckedLoader` calls it through `super()`,
/// `ReplacingLoader` replaces it with another stale writer, and `CheckedResettingLoader` calls
/// it through `super()` and invalidates.
const MODELS: &str = r#"from functools import cached_property


class Base:
    def __init__(self) -> None:
        self.items: list[int] = []

    @cached_property
    def total(self) -> int:
        return len(self.items)


class Growing(Base):
    def grow(self, x: int) -> None:
        self.items.append(x)


class Fixed(Base):
    def show(self) -> int:
        return self.total


def show_base(b: Base) -> int:
    return b.total


class Loader:
    def __init__(self) -> None:
        self.rows: list[int] = []

    @cached_property
    def count(self) -> int:
        return len(self.rows)

    def load(self, rows: list[int]) -> None:
        self.rows = rows


class CheckedLoader(Loader):
    def load(self, rows: list[int]) -> None:
        super().load(rows)
        self.check()

    def check(self) -> int:
        return self.count


class ResettingLoader(Loader):
    def load(self, rows: list[int]) -> None:
        self.rows = rows
        del self.count

    def check(self) -> int:
        return self.count


class ReplacingLoader(Loader):
    def load(self, rows: list[int]) -> None:
        self.rows = list(rows)

    def check(self) -> int:
        return self.count


class CheckedResettingLoader(Loader):
    def load(self, rows: list[int]) -> None:
        super().load(rows)
        self.__dict__.pop("count", None)

    def check(self) -> int:
        return self.count
"#;

#[test]
fn mut111_follows_the_writers_an_instance_runs() {
    let p = Project::new("mut111_instances");
    p.write("pkg/__init__.py", "")
        .write("pkg/models.py", MODELS);
    let diags = diagnostics(&p, &["--extend-select", "MUT111"]);
    let m = "pkg/models.py";
    // A `Base` may be a `Growing`; a `Fixed` never runs `Growing.grow`. `Loader.load` runs on a
    // `CheckedLoader` through `super()`, not on a `ResettingLoader`; a `ReplacingLoader` runs
    // its own stale writer; a `CheckedResettingLoader` invalidates after the call.
    assert_eq!(
        reads(&diags),
        vec![
            d(m, 24, "show_base", "Base.total"),
            d(m, 45, "CheckedLoader.check", "Loader.count"),
            d(m, 62, "ReplacingLoader.check", "Loader.count"),
        ],
        "{diags:#?}"
    );
    let message = |qualname: &str| {
        diags
            .iter()
            .find(|d| d["rule_code"] == "MUT111" && d["qualname"] == qualname)
            .unwrap()["message"]
            .clone()
    };
    assert_eq!(
        message("CheckedLoader.check"),
        "`CheckedLoader.check` reads `count`, which `Loader.load` can leave stale"
    );
    assert_eq!(
        message("ReplacingLoader.check"),
        "`ReplacingLoader.check` reads `count`, which `ReplacingLoader.load` can leave stale"
    );
}

/// `Chain` replaces `Signature.apply` without calling it and reaches `Signature.freeze` through
/// `super()`, and rebinds what `type` reads.
const SIGNATURES: &str = r#"from functools import cached_property


class Signature:
    def __init__(self, tasks: list[int]) -> None:
        self.tasks = tasks

    @cached_property
    def type(self) -> int:
        return len(self.tasks)

    def apply(self) -> int:
        return self.type

    def freeze(self) -> int:
        return self.type


class Chain(Signature):
    def apply(self) -> int:
        return 0

    def freeze(self) -> int:
        return super().freeze()

    def unroll(self) -> None:
        self.tasks = list(reversed(self.tasks))


def describe(sig: Signature) -> int:
    return sig.type
"#;

#[test]
fn a_read_of_self_in_a_method_is_one_of_the_instances_running_it() {
    let p = Project::new("mut111_replaced_readers");
    p.write("pkg/__init__.py", "")
        .write("pkg/canvas.py", SIGNATURES);
    let diags = diagnostics(&p, &["--extend-select", "MUT111"]);
    let m = "pkg/canvas.py";
    // A `Chain` never runs `Signature.apply`, and runs `Signature.freeze` through `super()`. A
    // `Signature` parameter may be a `Chain`.
    assert_eq!(
        reads(&diags),
        vec![
            d(m, 16, "Signature.freeze", "Signature.type"),
            d(m, 31, "describe", "Signature.type"),
        ],
        "{diags:#?}"
    );
}

/// `Base.context` runs on a `Mixed` through the mixin's `super()`, which its MRO takes to `Base`,
/// on an `OldStyle` and on a `Copied` through `super(Cls, obj)`, never on a `Replacing` or on a
/// `Delegating`, which calls it on another object. A library class between two definitions
/// passes `super()` on unless it defines the name: `DictMixed` runs `Base.context` past `dict`,
/// `DictCopy` runs `dict.copy`, never `Copying.copy`.
const CHAINED_VIEWS: &str = r#"from functools import cached_property


class Base:
    model = None

    @cached_property
    def label(self):
        return self.model.name

    def context(self):
        return {"label": self.label}


class Mixin:
    def context(self):
        ctx = super().context()
        ctx["mixed"] = True
        return ctx


class Mixed(Mixin, Base):
    def get(self, model):
        self.model = model
        return self.context()


class OldStyle(Base):
    def context(self):
        return super(OldStyle, self).context()

    def get(self, model):
        self.model = model
        return self.context()


class Copied(Base):
    def context(self):
        other = Copied()
        return super(Copied, other).context()

    def get(self, model):
        self.model = model
        return self.context()


class Replacing(Base):
    def context(self):
        return {}

    def get(self, model):
        self.model = model
        return self.context()


class Delegating(Base):
    def __init__(self, inner):
        self.inner = inner

    def context(self):
        return self.inner.context()

    def get(self, model):
        self.model = model
        return self.context()


class DictMixed(Mixin, dict, Base):
    def get(self, model):
        self.model = model
        return self.context()


class Copying(Base):
    def copy(self):
        return {"label": self.label}


class CopyMixin:
    def copy(self):
        return super().copy()


class DictCopy(CopyMixin, dict, Copying):
    def refresh(self, model):
        self.model = model
        return self.copy()
"#;

#[test]
fn a_method_reached_through_super_runs_on_each_class_whose_mro_reaches_it() {
    let p = Project::new("mut111_super_chains");
    p.write("pkg/__init__.py", "")
        .write("pkg/views.py", CHAINED_VIEWS);
    let diags = diagnostics(&p, &["--extend-select", "MUT111"]);
    assert_eq!(
        reads(&diags),
        vec![d("pkg/views.py", 12, "Base.context", "Base.label")],
        "{diags:#?}"
    );
    let related: Vec<u64> = diags[0]["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["line"].as_u64().unwrap())
        .collect();
    // The writers `Mixed.get`, `OldStyle.get`, `Copied.get`, `DictMixed.get` and
    // `DictCopy.refresh` (its instances run `Base.context`, the only definition of the name),
    // not `Replacing.get` (line 52) nor `Delegating.get` (line 64). No read of `Copying.copy`.
    assert_eq!(related, vec![24, 33, 43, 70, 86], "{diags:#?}");
}

/// Production classes: `Model`'s writers run on a test subclass with a cached property and on a
/// production one, `Keyed.bump` on a test subclass whose `__hash__` reads `key`.
const PRODUCTION_FAMILY: &str = r#"from functools import cached_property


class Model:
    def __init__(self):
        self.items = []

    def add(self, x):
        self.items.append(x)

    def reset(self):
        self.items = []


class Totals(Model):
    @cached_property
    def total(self):
        return sum(self.items)


class Keyed:
    def __init__(self):
        self.key = 0

    def bump(self):
        self.key += 1
"#;

/// Test classes deriving from the production ones: `Counted` caches `count`, `PlainTotals`
/// replaces `total` with a plain attribute and writes `items` itself.
const TEST_FAMILY: &str = r#"from functools import cached_property

from pkg.model import Keyed, Model, Totals


class Counted(Model):
    @cached_property
    def count(self):
        return len(self.items)


class HashedKey(Keyed):
    def __hash__(self):
        return hash(self.key)


class PlainTotals(Totals):
    total = 0

    def grow(self, x):
        self.items.append(x)
"#;

const TEST_READS: &str = r#"from tests.fakes import Counted


def test_count():
    c = Counted()
    assert c.count == 0
    c.add(1)
    assert c.count == 0
"#;

/// Production code holds no instance of a test module's class: a production writer is reported
/// only for what production classes read, and its tier only from them. Test code holds both, so
/// its writers and its reads after a production writer keep the test classes.
#[test]
fn production_writers_leave_out_what_test_classes_read() {
    let p = Project::new("mut111_test_classes");
    p.write("pkg/__init__.py", "")
        .write("pkg/model.py", PRODUCTION_FAMILY)
        .write("tests/fakes.py", TEST_FAMILY)
        .write("tests/test_counted.py", TEST_READS);
    let diags = diagnostics(&p, &["--extend-select", "MUT101,MUT107,MUT111"]);
    let rows: Vec<(String, u64, String, String, bool)> = diags
        .iter()
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
                d["certainty"] == "exact",
            )
        })
        .collect();
    let row = |rule: &str, line: u64, qualname: &str, target: &str, exact: bool| {
        (rule.into(), line, qualname.into(), target.into(), exact)
    };
    // `Model`'s writers are reported for `Totals.total` alone, exact although `PlainTotals` reads no
    // cached value: no production code builds a `PlainTotals`. Neither `Counted.count` nor
    // `HashedKey.__hash__` turns a production writer into a report. The test's read of `count`
    // after `Model.add` keeps its report. `PlainTotals.grow` runs only on instances whose `total`
    // is the class attribute `0`, which replaces the cached property.
    assert_eq!(
        rows,
        vec![
            row("MUT101", 9, "Model.add", "Totals.items->total", true),
            row("MUT101", 12, "Model.reset", "Totals.items->total", true),
            row("MUT111", 6, "test_count", "Counted.count", true),
        ],
        "{diags:#?}"
    );
}

/// A subclass in another module reads the property of its base, whose writer is in the base's
/// module, and so does a reader typed with the base.
const BASE: &str = r#"from functools import cached_property


class Document:
    def __init__(self, text: str) -> None:
        self.text = text

    @cached_property
    def words(self) -> int:
        return len(self.text.split())

    def replace(self, text: str) -> None:
        self.text = text
"#;

const DERIVED: &str = r#"from pkg.base import Document


class Page(Document):
    def append(self, more: str) -> None:
        self.text = self.text + more

    def summary(self) -> str:
        return f"{self.words} words"


def count_words(doc: Document) -> int:
    return doc.words
"#;

#[test]
fn mut111_reports_readers_in_other_modules_than_the_writer() {
    let p = Project::new("mut111_modules");
    p.write("pkg/__init__.py", "")
        .write("pkg/base.py", BASE)
        .write("pkg/derived.py", DERIVED);
    let diags = diagnostics(&p, &["--select", "MUT111"]);
    let derived = "pkg/derived.py";
    assert_eq!(
        reads(&diags),
        vec![
            d(derived, 9, "Page.summary", "Document.words"),
            d(derived, 13, "count_words", "Document.words"),
        ],
        "{diags:#?}"
    );
    // `MUT101` need not be selected. Every writer that runs on the instances is related.
    assert!(diags.iter().all(|d| d["rule_code"] == "MUT111"));
    let summary = &diags[0];
    assert_eq!(
        summary["message"],
        "`Page.summary` reads `words`, which `Document.replace` can leave stale"
    );
    let related: Vec<(&str, u64)> = summary["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["path"].as_str().unwrap(), r["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(related, vec![("pkg/base.py", 13), (derived, 6)]);
    assert_eq!(
        diags[1]["message"],
        "`count_words` reads `words`, which `Document.replace` can leave stale"
    );
}

/// `count` readers of `total` (written by `add`) and `seen` readers of `size` (written by
/// `grow`), each a function of its own.
fn cart(total: usize, size: usize) -> String {
    let mut code = String::from(
        "from functools import cached_property\n\n\nclass Cart:\n    def __init__(self):\n        self.items = []\n        self.n = 0\n\n    @cached_property\n    def total(self):\n        return sum(self.items)\n\n    @cached_property\n    def size(self):\n        return self.n * 2\n\n    def add(self, x):\n        self.items.append(x)\n\n    def grow(self):\n        self.n += 1\n",
    );
    for i in 0..total {
        code.push_str(&format!(
            "\n\ndef total_{i:02}(c: Cart):\n    return c.total\n"
        ));
    }
    for i in 0..size {
        code.push_str(&format!(
            "\n\ndef size_{i:02}(c: Cart):\n    return c.size\n"
        ));
    }
    code
}

#[test]
fn mut111_folds_readers_of_one_property_after_the_same_writes() {
    let p = Project::new("mut111_fold");
    // Eleven readers of `total` fold into the first; ten readers of `size`, whose writes differ,
    // stay one report each.
    p.write("cart.py", &cart(11, 10));
    let diags = diagnostics(&p, &["--select", "MUT111"]);
    let found = reads(&diags);
    assert_eq!(found.len(), 11, "{diags:#?}");
    assert_eq!(found[0].2, "total_00");
    assert!(found[1..].iter().all(|r| r.3 == "Cart.size"), "{found:#?}");
    let first = diags.iter().find(|d| d["qualname"] == "total_00").unwrap();
    assert_eq!(
        first["message"],
        "`total_00` reads `total`, which `Cart.add` can leave stale (+10 more functions reading it after the same writes)"
    );
    // A suppression sees every reader: ten are left, which are not folded.
    let suppressed = cart(11, 0).replacen(
        "    return c.total\n",
        "    return c.total  # heki: ignore[MUT111]\n",
        1,
    );
    p.write("cart.py", &suppressed);
    let diags = diagnostics(&p, &["--select", "MUT111"]);
    assert_eq!(reads(&diags).len(), 10, "{diags:#?}");
    assert!(
        diags
            .iter()
            .all(|d| !d["message"].as_str().unwrap().contains("more")),
        "{diags:#?}"
    );
}

#[test]
fn mut111_is_opt_in_and_counts_suppressed_writes() {
    let p = Project::new("mut111_selection");
    p.write("pkg/__init__.py", "")
        .write("pkg/parser.py", PARSER)
        .write("pkg/helpers.py", HELPERS);
    // Neither the default rules nor the `MUT` prefix select it. The prefix selects `MUT101`,
    // which is not experimental.
    for (args, writes) in [(&[][..], false), (&["--select", "MUT"], true)] {
        let diags = diagnostics(&p, args);
        assert!(reads(&diags).is_empty(), "{diags:#?}");
        let found = diags.iter().any(|d| d["rule_code"] == "MUT101");
        assert_eq!(found, writes, "{diags:#?}");
    }
    let by_slug = diagnostics(&p, &["--select", "cached-property-stale-read"]);
    assert_eq!(reads(&by_slug).len(), 4);

    // A suppressed write still makes the property stale; `per-file-ignores` and an inline
    // suppression at a read remove the reports there.
    p.write(
        "pkg/parser.py",
        &PARSER
            .replace("self.raw = doc\n", "self.raw = doc  # heki: ignore[MUT101]\n")
            .replace(
                "return self.__dict__.get(\"dialect\")\n",
                "return self.__dict__.get(\"dialect\")  # heki: ignore[MUT111]\n",
            ),
    )
    .write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT111\"]\nper-file-ignores = { \"pkg/helpers.py\" = [\"MUT111\"] }\n",
    );
    let diags = diagnostics(&p, &[]);
    assert!(
        diags.iter().all(|d| d["rule_code"] == "MUT111"),
        "{diags:#?}"
    );
    let qualnames: Vec<String> = reads(&diags).into_iter().map(|r| r.2).collect();
    assert_eq!(qualnames, vec!["Parser.parse_one", "Parser.is_draft"]);

    let (code, doc, _) = p.heki(&["rule", "MUT111", "--full"]);
    assert_eq!(code, 0);
    assert!(
        doc.starts_with("# cached-property-stale-read (MUT111)\n\n"),
        "{doc}"
    );
    let sections = [
        "\n## What it does\n",
        "\n## Why is this bad?\n",
        "\n## Example\n",
        "\nUse instead:\n",
        "\n## How to fix\n",
        "\n## Fix safety\n",
    ];
    let positions: Vec<usize> = sections
        .iter()
        .map(|s| doc.find(s).unwrap_or_else(|| panic!("{s}: {doc}")))
        .collect();
    assert!(positions.is_sorted(), "{doc}");
}

/// Python 3.11 runs a list, set, or dict comprehension in a scope of its own, and Python 3.12 in
/// the function holding it. A read in one is a read of that function under every target version,
/// with one report per function and property, whatever the paths of the run: a package that
/// types the object read in the comprehension adds no report of the comprehension's own.
#[test]
fn a_read_in_a_comprehension_is_one_of_the_function_around_it() {
    let p = Project::new("mut111_comprehension_scopes");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n",
    )
    .write("pkgb/__init__.py", "")
    .write(
        "pkgb/check.py",
        r#"from functools import cached_property


class Check:
    def __init__(self, names: list[str]) -> None:
        self.names = names

    @cached_property
    def table(self) -> dict[str, int]:
        return {n: len(n) for n in self.names}

    def rename(self, name: str) -> None:
        self.names.append(name)

    def compare(self) -> list[int]:
        return [self.table[n] for n in self.names]

    def mixed(self) -> list[str]:
        from pkgc.factory import other

        return [n for n in self.table if n in {k for k in other().table}]
"#,
    )
    .write("pkgc/__init__.py", "")
    .write(
        "pkgc/factory.py",
        "from pkgb.check import Check\n\n\ndef other() -> Check:\n    return Check([])\n",
    );
    let expected = vec![
        d("pkgb/check.py", 16, "Check.compare", "Check.table"),
        d("pkgb/check.py", 21, "Check.mixed", "Check.table"),
    ];
    for version in ["py311", "py312"] {
        for paths in [&["pkgb"][..], &["pkgb", "pkgc"]] {
            let mut args = paths.to_vec();
            args.extend(["--select", "MUT111", "--target-version", version]);
            let diags = diagnostics(&p, &args);
            assert_eq!(reads(&diags), expected, "{version} {paths:?}: {diags:#?}");
        }
    }
}

/// `set_state` and `set_all` remove the entry of every name of a constant display from the
/// instance `__dict__` after the write, and `restart` before it: nothing is left stale. Each
/// writer of `Kept` leaves the value on a path: a `break`, an item the loop skips, names other
/// than the property's, a read or a `self` call before a later write, a `return`, a name of
/// unknown value. `Later` clears after another loop and keeps a loop over every key of the
/// namespace.
const CLEARED_BY_LOOPS: &str = r#"from functools import cached_property


class Hub:
    def __init__(self):
        self.state = 0

    @cached_property
    def is_running(self):
        return self.state == 1

    def set_state(self, state):
        self.state = state
        for attr in ("is_running", "is_stopping"):
            self.__dict__.pop(attr, None)

    def set_all(self, state):
        self.state = state
        cache = vars(self)
        for attr in ["is_running"]:
            cache.pop(attr, None)
        else:
            pass

    def restart(self, state):
        for attr in ("is_running",):
            del self.__dict__[attr]
        self.state = state


def poll(hub: Hub):
    return hub.is_running


class Kept:
    def __init__(self):
        self.state = 0
        self.flag = False

    @cached_property
    def is_running(self):
        return self.state == 1

    def log(self):
        print(self.is_running)

    def stop_early(self, state):
        self.state = state
        for attr in ("is_running", "is_stopping"):
            if self.flag:
                break
            self.__dict__.pop(attr, None)

    def skip_one(self, state):
        self.state = state
        for attr in ("is_running", "is_stopping"):
            if attr != "is_running":
                self.__dict__.pop(attr, None)

    def other_names(self, state):
        self.state = state
        for attr in ("is_stopping",):
            self.__dict__.pop(attr, None)

    def read_between(self, states):
        for attr in ("is_running", "is_stopping"):
            self.__dict__.pop(attr, None)
            print(self.is_running)
            self.state = states[attr]

    def call_between(self, states):
        for attr in ("is_running", "is_stopping"):
            self.__dict__.pop(attr, None)
            self.log()
            self.state = states[attr]

    def return_early(self, state):
        self.state = state
        for attr in ("is_stopping", "is_running"):
            if self.flag:
                return
            self.__dict__.pop(attr, None)

    def by_name(self, state, attr):
        self.state = state
        self.__dict__.pop(attr, None)


class Later:
    def __init__(self):
        self.state = 0

    @cached_property
    def is_running(self):
        return self.state == 1

    def after_a_loop(self, state, names):
        for name in names:
            print(name)
        self.state = state
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)

    def every_key(self, state):
        self.state = state
        for attr in list(self.__dict__):
            self.__dict__.pop(attr, None)

    def name_beside_a_loop(self, state, names):
        self.state = state
        for name in names:
            print(name)
        self.__dict__.pop(names[0], None)

    def read(self):
        return self.is_running
"#;

#[test]
fn a_loop_over_constant_names_clears_each_entry() {
    let p = Project::new("mut101_loop_clears");
    p.write("app.py", CLEARED_BY_LOOPS);
    let diags = diagnostics(&p, &["--select", "MUT101,MUT111"]);
    let writes: Vec<(&str, u64, &str)> = (diags.iter())
        .filter(|d| d["rule_code"] == "MUT101")
        .map(|d| {
            let qualname = d["qualname"].as_str().unwrap();
            (
                qualname,
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        writes,
        vec![
            ("Kept.stop_early", 48, "heuristic"),
            ("Kept.skip_one", 55, "heuristic"),
            ("Kept.other_names", 61, "heuristic"),
            ("Kept.read_between", 69, "heuristic"),
            ("Kept.call_between", 75, "heuristic"),
            ("Kept.return_early", 78, "heuristic"),
            ("Kept.by_name", 85, "heuristic"),
            ("Later.every_key", 105, "heuristic"),
            ("Later.name_beside_a_loop", 110, "heuristic"),
        ],
        "{diags:#?}"
    );
    assert!(
        reads(&diags)
            .iter()
            .all(|(_, _, _, target)| target == "Kept.is_running" || target == "Later.is_running"),
        "{diags:#?}"
    );
}

/// A loop that removes the entry and then puts a value back under it, as an attribute store,
/// an item store, `setdefault`, or `update` through the namespace, or `setattr` with the loop's
/// item, leaves a value behind: the write after it is reported, heuristic, as the value is one
/// the store put there and no getter computed. Storing another constant name, by any of these,
/// or removing the entry twice, leaves it removed.
const RESTORED_BY_LOOPS: &str = r#"from functools import cached_property


class Restored:
    def __init__(self):
        self.state = 0

    @cached_property
    def is_running(self):
        return self.state == 1

    def store_again(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.is_running = self.state == 1
        self.state = state

    def item_again(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__[attr] = False
        self.state = state

    def setattr_again(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            setattr(self, attr, False)
        self.state = state

    def default_again(self, state):
        cache = vars(self)
        for attr in ("is_running",):
            cache.pop(attr, None)
            cache.setdefault(attr, False)
        self.state = state

    def update_again(self, state, values):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update(values)
        self.state = state

    def other_name(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.stamp = 1
            setattr(self, "stamp", 2)
            self.__dict__["stamp"] = 3
            vars(self).setdefault("stamp", 4)
            print(attr, id(self))
        self.state = state

    def popped_twice(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.pop(attr, None)
        self.state = state

    def keyword_again(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update(is_running=False)
        self.state = state

    def unpacked_again(self, state, values):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            vars(self).update(**values)
        self.state = state

    def display_again(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update({attr: False})
        self.state = state

    def other_keys(self, state):
        for attr in ("is_running",):
            self.__dict__.pop(attr, None)
            self.__dict__.update(stamp=1)
            self.__dict__.update({"stamp": 2})
            vars(self).update(stamp=3, ticks=0)
        self.state = state


def poll(r: Restored):
    return r.is_running
"#;

/// `update` in the loop stores the entry again under a keyword, a `**` mapping, or a display keyed
/// by the item, and leaves it cleared when its keywords and display keys name other entries.
#[test]
fn a_loop_that_stores_a_removed_entry_again_keeps_it() {
    let p = Project::new("mut101_loop_restores");
    p.write("app.py", RESTORED_BY_LOOPS);
    let diags = diagnostics(&p, &["--select", "MUT101"]);
    let writes: Vec<(&str, u64, &str)> = (diags.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        writes,
        vec![
            ("Restored.store_again", 16, "heuristic"),
            ("Restored.item_again", 22, "heuristic"),
            ("Restored.setattr_again", 28, "heuristic"),
            ("Restored.default_again", 35, "heuristic"),
            ("Restored.update_again", 41, "heuristic"),
            ("Restored.keyword_again", 63, "heuristic"),
            ("Restored.unpacked_again", 69, "heuristic"),
            ("Restored.display_again", 75, "heuristic"),
        ],
        "{diags:#?}"
    );
}

/// A removal of the entry, then a store through the namespace, without a loop: the store under
/// the property's name or under keys heki cannot list may put a value back, so the write after
/// it is reported, heuristic, and so is a read of the property in another function. A store
/// under another constant key, by a keyword or an item, leaves the entry removed. A read of the
/// property after it (`ready`) computes the value from the old state, and its write stays exact.
const STORED_BACK: &str = r#"from functools import cached_property


class Machine:
    def __init__(self, extra: dict[str, int]):
        self.state = 0
        self.extra = extra

    @cached_property
    def running(self):
        return self.state == 1

    def merge(self, state):
        self.__dict__.pop("running", None)
        self.__dict__.update(self.extra)
        self.state = state


class Keyword(Machine):
    def merge(self, state):
        self.__dict__.pop("running", None)
        vars(self).update(running=False)
        self.state = state


class Item(Machine):
    def merge(self, state):
        del self.running
        self.__dict__["running"] = False
        self.state = state


class Stamp(Machine):
    def merge(self, state):
        self.__dict__.pop("running", None)
        self.__dict__.update(stamp=1)
        self.__dict__["ticks"] = 0
        self.state = state


class Ready(Machine):
    def merge(self, state):
        self.__dict__.pop("running", None)
        self.__dict__.update(stamp=1)
        ready = self.running
        self.state = state
        return ready


def poll(m: Machine):
    return m.running


def poll_keyword(m: Keyword):
    return m.running


def poll_stamp(m: Stamp):
    return m.running


def poll_ready(m: Ready):
    return m.running
"#;

#[test]
fn a_store_after_a_removal_may_put_a_value_back() {
    let p = Project::new("mut111_stored_back");
    p.write("app.py", STORED_BACK);
    let diags = diagnostics(&p, &["--select", "MUT101,MUT111"]);
    let got: Vec<(&str, &str, u64, &str)> = (diags.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("MUT101", "Machine.merge", 16, "heuristic"),
            ("MUT101", "Keyword.merge", 23, "heuristic"),
            ("MUT101", "Item.merge", 30, "heuristic"),
            ("MUT101", "Ready.merge", 46, "exact"),
            ("MUT111", "poll", 51, "heuristic"),
            ("MUT111", "poll_keyword", 55, "heuristic"),
            ("MUT111", "poll_ready", 63, "exact"),
        ],
        "{diags:#?}"
    );
}

/// A method that removes the entry and then reads the property makes the getter run again at
/// the read, from the attributes as they are then: the read is no stale one, also when the
/// removal is through `vars(self)`. A removal on one path only, or a store under keys heki
/// cannot list between the removal and the read, leaves the read reported, the latter
/// heuristic, as only a stored value may be there. The other function's read stays exact.
const RELOADED: &str = r#"from functools import cached_property


class Settings:
    def __init__(self, path: str) -> None:
        self.path = path

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def set_path(self, path: str) -> None:
        self.path = path

    def reload(self) -> str:
        self.__dict__.pop("config", None)
        return self.config

    def reload_vars(self) -> str:
        vars(self).pop("config", None)
        return self.config

    def reload_some(self, force: bool) -> str:
        if force:
            self.__dict__.pop("config", None)
        return self.config

    def restore(self, saved: dict[str, str]) -> str:
        self.__dict__.pop("config", None)
        self.__dict__.update(saved)
        return self.config

    def forget(self) -> None:
        if "config" in self.__dict__:
            del self.__dict__["config"]


def show(s: Settings) -> str:
    return s.config
"#;

#[test]
fn a_read_after_the_method_removed_the_entry_computes_it_again() {
    let p = Project::new("mut111_reloaded");
    p.write("app.py", RELOADED);
    let diags = diagnostics(&p, &["--select", "MUT111"]);
    let got: Vec<(&str, u64, &str)> = (diags.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("Settings.reload_some", 26, "exact"),
            ("Settings.restore", 31, "heuristic"),
            ("show", 39, "exact"),
        ],
        "{diags:#?}"
    );
}

/// A read after the method's own removal computes the value, and a later read gets that value:
/// neither is reported. A `self` call or a write of another attribute between the two may
/// change what the getter reads, so the later read is reported, heuristic.
const READ_AGAIN: &str = r#"from functools import cached_property


class Settings:
    def __init__(self, path: str) -> None:
        self.path = path
        self.loads = 0

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def set_path(self, path: str) -> None:
        self.path = path

    def reload(self) -> str:
        self.__dict__.pop("config", None)
        if self.config:
            return self.config
        return ""

    def reload_and_log(self) -> str:
        self.__dict__.pop("config", None)
        first = self.config
        self.log(first)
        return self.config

    def reload_and_count(self) -> str:
        self.__dict__.pop("config", None)
        first = self.config
        self.loads += 1
        return first + self.config

    def log(self, text: str) -> None:
        print(text)
"#;

#[test]
fn a_read_after_the_read_that_computed_the_value_gets_that_value() {
    let p = Project::new("mut111_read_again");
    p.write("app.py", READ_AGAIN);
    let diags = diagnostics(&p, &["--select", "MUT111"]);
    let got: Vec<(&str, u64, &str)> = (diags.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("Settings.reload_and_log", 26, "heuristic"),
            ("Settings.reload_and_count", 32, "heuristic"),
        ],
        "{diags:#?}"
    );
}

/// A `self` call of a method that reads the property may compute the value and then change what
/// the getter reads (`_apply_overrides` rebinds the path after its read): a read after the call
/// is reported, heuristic. A method that also removes the entry whenever it returns, or a
/// removal after the call, leaves no value behind for the read.
const READ_BY_CALLS: &str = r#"from functools import cached_property


class Settings:
    def __init__(self, path: str) -> None:
        self.path = path

    @cached_property
    def config(self) -> str:
        return "loaded:" + self.path

    def set_path(self, path: str) -> None:
        self.path = path

    def _apply_overrides(self) -> None:
        if "override" in self.config:
            self.path = self.path + ".override"

    def _apply_and_forget(self) -> None:
        if "override" in self.config:
            self.path = self.path + ".override"
        self.__dict__.pop("config", None)

    def reload(self) -> tuple[str, str]:
        self.__dict__.pop("config", None)
        first = self.config
        self._apply_overrides()
        return first, self.config

    def reload_overridden(self) -> str:
        self.__dict__.pop("config", None)
        self._apply_overrides()
        return self.config

    def reload_forgetting(self) -> tuple[str, str]:
        self.__dict__.pop("config", None)
        first = self.config
        self._apply_and_forget()
        return first, self.config

    def reload_checked(self) -> tuple[str, str]:
        self.__dict__.pop("config", None)
        first = self.config
        self._apply_overrides()
        self.__dict__.pop("config", None)
        return first, self.config
"#;

#[test]
fn a_read_after_a_call_that_reads_the_property_may_get_a_changed_value() {
    let p = Project::new("mut111_read_by_calls");
    p.write("app.py", READ_BY_CALLS);
    let diags = diagnostics(&p, &["--select", "MUT111"]);
    let got: Vec<(&str, u64, &str)> = (diags.iter())
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("Settings._apply_overrides", 16, "exact"),
            ("Settings._apply_and_forget", 20, "exact"),
            ("Settings.reload", 28, "heuristic"),
            ("Settings.reload_overridden", 33, "heuristic"),
        ],
        "{diags:#?}"
    );
}

/// A removal loop leaves the entry empty only if neither evaluating an argument nor
/// applying the update puts the entry back. Each class has just one writer and reader.
#[test]
fn a_namespace_update_after_a_removal_may_cache_a_value_again() {
    let p = Project::new("mut111_update_arguments");
    let mut expected = Vec::new();
    for (name, update, stale) in [
        (
            "read",
            "self.__dict__.update(stamp=getattr(self, attr))",
            true,
        ),
        (
            "check",
            "vars(self).update(stamp=hasattr(self, attr))",
            true,
        ),
        (
            "direct",
            "vars(self).update(stamp=object.__getattribute__(self, attr))",
            true,
        ),
        (
            "other",
            "vars(self).update(stamp=getattr(self, 'state'))",
            false,
        ),
        ("keys", "vars(self).update({'xy': 1}.keys())", true),
        ("strings", "vars(self).update(tuple({'xy': 1}))", true),
        ("rebuilt", "vars(self).update(dict({'xy': 1}.keys()))", true),
        ("items", "vars(self).update({'xy': 1}.items())", false),
        ("copy", "vars(self).update({'xy': 1}.copy())", false),
        (
            "pairs",
            "vars(self).update((k, 1) for k in {'xy': 1}.keys())",
            false,
        ),
        (
            "wrapped",
            "vars(self).update(dict({'xy': 1}.items()))",
            false,
        ),
        (
            "built",
            "vars(self).update(dict((k, 1) for k in ('stamp',)))",
            false,
        ),
        (
            "unchanged",
            "vars(self).update(list((k, 1) for k in ('stamp',)))",
            false,
        ),
        (
            "appended",
            "rows = list((k, None) for k in ('stamp',))\nrows.append((attr, False))\nself.__dict__.update(rows)",
            true,
        ),
        (
            "sorted_rows",
            "rows = sorted((k, None) for k in ('stamp',))\nrows.append((attr, False))\nvars(self).update(tuple(rows))",
            true,
        ),
        (
            "aliased",
            "rows = dict((k, 1) for k in ('stamp',))\nalias = rows\nalias[attr] = False\nvars(self).update(rows)",
            true,
        ),
    ] {
        let update = update.replace('\n', "\n            ");
        let path = format!("{name}.py");
        p.write(
            &path,
            &format!(
                r#"from functools import cached_property


class Machine:
    def __init__(self):
        self.state = 0

    @cached_property
    def x(self):
        return self.state == 1

    def advance(self):
        for attr in ("x",):
            self.__dict__.pop(attr, None)
            {update}
        self.state = 1


def value(m: Machine):
    return m.x
"#
            ),
        );
        if stale {
            expected.push((path.clone(), "MUT101", "Machine.advance"));
            expected.push((path, "MUT111", "value"));
        }
    }
    let diags = diagnostics(&p, &["--select", "MUT101,MUT111"]);
    let mut got: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["rule_code"].as_str().unwrap(),
                d["qualname"].as_str().unwrap(),
            )
        })
        .collect();
    got.sort();
    expected.sort();
    assert_eq!(got, expected);
}

/// A listing whose cached properties reach `is_searchable`, which a mixin earlier in the MRO
/// replaces with a class attribute (`is_searchable = True`, also annotated with a value), and
/// classes without it.
const REPLACED_LISTING: &str = r#"from functools import cached_property


class BaseListing:
    model = None

    def __init__(self, request):
        self.request = request

    @cached_property
    def is_searchable(self):
        return bool(self.model and self.results_url)

    @cached_property
    def results_url(self):
        return self.get_results_url()

    def get_results_url(self):
        return None

    def get_search_form(self):
        if not self.is_searchable:
            return None
        return dict(self.request)

    @cached_property
    def search_form(self):
        return self.get_search_form()

    @cached_property
    def is_searching(self):
        return bool(self.search_form)

    def get_valid_orderings(self):
        if self.is_searching:
            return []
        return ["ord"]


class PageListingMixin:
    is_searchable = True

    def get_valid_orderings(self):
        return [*super().get_valid_orderings(), "title"]


class PageIndex(PageListingMixin, BaseListing):
    pass


class ExplorableIndex(PageIndex):
    def get(self, parent):
        self.parent_page = parent
        return self.get_valid_orderings()

    def get_results_url(self):
        return f"/explore/{self.parent_page}/"


class TypeUse(PageIndex):
    def get(self, model):
        self.model = model
        return self.get_valid_orderings()


class AnnotatedMixin:
    is_searchable: bool = True


class AnnotatedIndex(AnnotatedMixin, BaseListing):
    def get(self, model):
        self.model = model
        return self.get_valid_orderings()


class DeclaredMixin:
    is_searchable: bool


class DeclaredIndex(DeclaredMixin, BaseListing):
    def get(self, model):
        self.model = model
        return self.get_valid_orderings()
"#;

/// A class attribute earlier in the MRO replaces a cached property of a later base: an instance
/// of `ExplorableIndex`, `TypeUse` or `AnnotatedIndex` reads the constant, so `is_searchable` is
/// no cached value there and `search_form` and `is_searching` read neither `parent_page` nor
/// `model` through it. `results_url` still reads `parent_page` on an `ExplorableIndex`, and its
/// only reader, the getter of `is_searchable`, never runs there. An annotation without a value
/// (`DeclaredMixin`) binds nothing, so `DeclaredIndex` keeps its reports, and the readers of the
/// properties it leaves stale keep theirs.
#[test]
fn a_class_attribute_earlier_in_the_mro_replaces_a_cached_property() {
    let p = Project::new("mut111_replaced_by_class_attribute");
    p.write("pkg/__init__.py", "")
        .write("pkg/views.py", REPLACED_LISTING);
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
    // `Project::check` runs with `--fail-on warning`.
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/views.py:22:16: MUT111 [warning, heuristic] `BaseListing.get_search_form` reads `is_searchable`, which `DeclaredIndex.get` can leave stale",
            "pkg/views.py:32:21: MUT111 [warning, heuristic] `BaseListing.is_searching` reads `search_form`, which `DeclaredIndex.get` can leave stale",
            "pkg/views.py:35:12: MUT111 [warning, heuristic] `BaseListing.get_valid_orderings` reads `is_searching`, which `DeclaredIndex.get` can leave stale",
            "pkg/views.py:53:9: MUT101 [warning, heuristic] `ExplorableIndex.get` rebinds `self.parent_page`, read by `@cached_property` `results_url`, without invalidating it",
            "pkg/views.py:82:9: MUT101 [warning, heuristic] `DeclaredIndex.get` rebinds `self.model`, read by `@cached_property` `is_searchable`, without invalidating it",
            "pkg/views.py:82:9: MUT101 [warning, heuristic] `DeclaredIndex.get` rebinds `self.model`, read by `@cached_property` `is_searching`, without invalidating it",
            "pkg/views.py:82:9: MUT101 [warning, heuristic] `DeclaredIndex.get` rebinds `self.model`, read by `@cached_property` `search_form`, without invalidating it",
        ],
        "{stdout}"
    );
}

/// Mixins binding `size`, the name of a base's cached property, on one path of their body, under
/// `if TYPE_CHECKING:`, before a `del`, on both sides of an `if` or of a `try`, and always, and a
/// subclass of the base after each, writing what the property reads and reading it.
const CONDITIONAL_MIXINS: &str = r#"import os
from functools import cached_property
from typing import TYPE_CHECKING

ENABLED = os.environ.get("ENABLED") == "1"


class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.items)


class OneBranch:
    if ENABLED:
        size = 0


class TypeChecked:
    if TYPE_CHECKING:
        size = 0


class Deleted:
    size = 0
    del size


class BothBranches:
    if ENABLED:
        size = 0
    else:
        size = 1


class EitherHandler:
    try:
        import json
        size = 0
    except ImportError:
        size = 1


class Always:
    size = 0


class OneBranchThing(OneBranch, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class TypeCheckedThing(TypeChecked, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class DeletedThing(Deleted, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class BothBranchesThing(BothBranches, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class EitherHandlerThing(EitherHandler, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class AlwaysThing(Always, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size
"#;

/// Only a value the class body binds on every path that finishes it replaces the cached property
/// after it along the MRO. A binding on one path (`ENABLED` false binds nothing), one under
/// `if TYPE_CHECKING:` (never run), or one a `del` removes leaves the instance running the
/// property, so the subclass's write and read keep their reports. Both sides of an `if`, both
/// of a `try` and its handler, or a binding on the one path replace it.
#[test]
fn a_class_attribute_bound_on_some_paths_keeps_the_cached_property_after_it() {
    let p = Project::new("mut111_conditional_class_attribute");
    p.write("pkg/__init__.py", "")
        .write("pkg/things.py", CONDITIONAL_MIXINS);
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/things.py:53:9: MUT101 [warning, heuristic] `OneBranchThing.reset` rebinds `self.items`, read by `@cached_property` `size`, without invalidating it",
            "pkg/things.py:56:16: MUT111 [warning, heuristic] `OneBranchThing.show` reads `size`, which `OneBranchThing.reset` can leave stale",
            "pkg/things.py:61:9: MUT101 [warning, heuristic] `TypeCheckedThing.reset` rebinds `self.items`, read by `@cached_property` `size`, without invalidating it",
            "pkg/things.py:64:16: MUT111 [warning, heuristic] `TypeCheckedThing.show` reads `size`, which `TypeCheckedThing.reset` can leave stale",
            "pkg/things.py:69:9: MUT101 [warning, heuristic] `DeletedThing.reset` rebinds `self.items`, read by `@cached_property` `size`, without invalidating it",
            "pkg/things.py:72:16: MUT111 [warning, heuristic] `DeletedThing.show` reads `size`, which `DeletedThing.reset` can leave stale",
        ],
        "{stdout}"
    );
}

/// A later read of the same name contributes its related write, even though
/// its stronger guarantee applies only to the other object.
#[test]
fn a_cached_read_names_a_writer_reaching_its_first_reported_span() {
    let p = Project::new("mut111_writer_of_first_read");
    p.write(
        "app.py",
        r#"import sys
from functools import cached_property

class Base:
    @cached_property
    def cached(self):
        return self.value

    def reset(self, v):
        self.value = v

class Maybe:
    if sys.platform == "win32":
        reset = None

class Child(Maybe, Base):
    pass

class Other:
    @cached_property
    def cached(self):
        return self.value

    def update(self, v):
        self.value = v

def read(a: Child, b: Other):
    return a.cached + b.cached
"#,
    );
    let ds = diagnostics(&p, &["--select", "MUT111"]);
    assert_eq!(ds.len(), 1, "{ds:#?}");
    let d = &ds[0];
    assert_eq!(d["line"], 28);
    assert_eq!(d["column"], 12);
    assert_eq!(d["target"], "Base.cached");
    assert_eq!(d["certainty"], "heuristic");
    assert!(d["message"].as_str().unwrap().contains("Base.reset"));
    let related = d["related"].as_array().unwrap();
    assert_eq!(related.len(), 2);
    assert!(
        related[0]["message"]
            .as_str()
            .unwrap()
            .contains("Base.reset")
    );
    assert!(
        related[1]["message"]
            .as_str()
            .unwrap()
            .contains("Other.update")
    );
}

/// A possible replacement of the writer keeps a warning, including when an earlier
/// definition uses `super()`. A second available writer can establish the claim.
#[test]
fn an_exact_cached_read_requires_a_writer_the_instance_can_run() {
    let p = Project::new("mut111_conditional_writer");
    let source = r#"import sys
from functools import cached_property
from typing import TYPE_CHECKING


class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.items)

    def reset(self, items):
        self.items = items


class Maybe:
    if sys.version_info.major == 3:
        reset = None


class Hook:
    def reset(self, items):
        super().reset(items)


class Direct(Base):
    def show(self):
        return self.size


class Hidden(Maybe, Base):
    def show(self):
        return self.size


class Chained(Hook, Maybe, Base):
    def show(self):
        return self.size


class Another(Maybe, Base):
    def replace(self, items):
        self.items = items

    def show(self):
        return self.size


class Through(Hook, Base):
    def show(self):
        return self.size


class Constructed:
    if sys.version_info.major == 3:
        reset = object()


class Assigned:
    if sys.version_info.major == 3:
        reset = len


class Descriptor:
    if sys.version_info.major == 3:
        reset = property(lambda self: None)


class Deletion:
    if sys.version_info.major == 3:
        reset = None
        if sys.version_info.major == 0:
            del reset


class WithObject(Constructed, Base):
    def show(self):
        return self.size


class WithBuiltin(Assigned, Base):
    def show(self):
        return self.size


class WithDescriptor(Descriptor, Base):
    def show(self):
        return self.size


class WithDeletion(Deletion, Base):
    def show(self):
        return self.size


class Child(Base):
    def replace(self, items):
        self.items = items

    if sys.version_info.major == 3:
        replace = None
    else:
        reset = None

    def show(self):
        return self.size


class Dead(Base):
    if False:
        reset = None

    def show(self):
        return self.size


class Static(Base):
    if TYPE_CHECKING:
        reset = None

    def show(self):
        return self.size


class Blocked(Base):
    reset = None

    def show(self):
        return self.size


class Snapshot(Base):
    can_add = False
    can_edit = False
    can_delete = False
    max_items = 100
    if sys.version_info.major == 3:
        reset = None

    def show(self):
        return self.size
"#;
    p.write("m.py", source);
    let ds = diagnostics(&p, &["--select", "MUT111"]);
    let readers: Vec<_> = ds
        .iter()
        .map(|d| {
            (
                d["qualname"].as_str().unwrap(),
                d["certainty"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        readers,
        [
            ("Direct.show", "exact"),
            ("Hidden.show", "heuristic"),
            ("Chained.show", "heuristic"),
            ("Another.show", "exact"),
            ("Through.show", "exact"),
            ("WithObject.show", "heuristic"),
            ("WithBuiltin.show", "heuristic"),
            ("WithDescriptor.show", "heuristic"),
            ("WithDeletion.show", "heuristic"),
            ("Child.show", "heuristic"),
            ("Dead.show", "exact"),
            ("Static.show", "exact"),
            // More class attributes than methods still leave reset conditional.
            ("Snapshot.show", "heuristic"),
        ],
        "{ds:#?}"
    );
    assert!(
        ds[3]["message"]
            .as_str()
            .unwrap()
            .contains("Another.replace"),
        "{ds:#?}"
    );
}

#[test]
fn a_writer_can_overwrite_an_earlier_class_binding() {
    let p = Project::new("mut111_restored_writer");
    let write = "def reset(self, items): self.items = items";
    let condition = "if sys.version_info.major == 3:";
    let shadow = "final = lambda f: None\nreset = None";
    for (body, tier) in [
        (format!("reset = None\n{write}"), "exact"),
        (
            format!("reset = None\ndel reset\n{write}").replace("reset", "__reset"),
            "exact",
        ),
        (
            format!("reset = None\n{condition}\n    {write}"),
            "heuristic",
        ),
        (
            format!("{condition}\n    reset = None\n    {write}"),
            "heuristic",
        ),
        (
            format!("reset = None\n{write}\n{condition}\n    reset = None"),
            "heuristic",
        ),
        (
            format!("reset = None\ndef reset(self, items): pass\n{condition}\n    {write}"),
            "heuristic",
        ),
        (
            format!("reset = None\n{write}\ndef reset(self, items): pass"),
            "heuristic",
        ),
        (
            format!("{write}\ndef reset(self, items): pass"),
            "heuristic",
        ),
        (format!("reset = None\n@hide\n{write}"), "heuristic"),
        (format!("{shadow}\n{write}"), "exact"),
        (format!("{shadow}\n@final\n{write}"), "heuristic"),
    ] {
        let body = body.replace('\n', "\n    ");
        let source = format!(
            r#"import sys
from functools import cached_property
from typing import final

def hide(method):
    return None

class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.items)

    {body}

class Direct(Base):
    def show(self):
        return self.size
"#
        );
        p.write("m.py", &source);
        let ds = diagnostics(&p, &["--select", "MUT111"]);
        assert_eq!(ds.len(), 1, "{source}\n{ds:#?}");
        assert_eq!(ds[0]["qualname"], "Direct.show");
        assert_eq!(ds[0]["certainty"], tier, "{source}\n{ds:#?}");
    }
}

/// A class body that defines the writer more than once leaves one of its definitions bound, and
/// the summary of the name joins the writes of all of them. `typing.overload` signatures, and a
/// definition another one follows in the same block, are replaced on every path. Each arm of a
/// version check may be the one bound. The read is exact when every definition the body may
/// leave bound makes the write: not when the bound definition or one arm clears the cached
/// value first. In a `try` block, evaluating the later definition's default can raise and leave
/// the earlier one bound. A subclass defining the method twice may leave bound a definition that
/// does not reach the writer through `super()`.
#[test]
fn a_writer_defined_more_than_once_counts_every_bound_definition() {
    let p = Project::new("mut111_writer_definitions");
    let write = "def reset(self, items): self.items = items";
    let clear = "def reset(self, items): self.__dict__.pop('size', None); self.items = items";
    let overload = "@overload\ndef reset(self, items: list[int]) -> None: ...\n@overload\ndef reset(self, items: tuple[int, ...]) -> None: ...";
    let condition = "if sys.version_info >= (3, 12):";
    let forward = "def reset(self, items): super().reset(items)";
    let raising = write.replace("items)", "items=default())");
    // The class body of `Base`, the one of `Direct`, and the tier of the read.
    let cases = [
        (format!("{overload}\n{write}"), String::new(), "exact"),
        (
            format!("{overload}\n{write}").replace("reset", "__reset"),
            String::new(),
            "exact",
        ),
        (
            format!("{condition}\n    {write}\nelse:\n    {write}"),
            String::new(),
            "exact",
        ),
        (
            format!("{condition}\n    {write}\nelse:\n    {clear}"),
            String::new(),
            "heuristic",
        ),
        (format!("{write}\n{clear}"), String::new(), "heuristic"),
        (format!("{clear}\n{write}"), String::new(), "exact"),
        (
            format!("try:\n    {clear}\n    {raising}\nexcept ImportError:\n    pass"),
            String::new(),
            "heuristic",
        ),
        (write.to_owned(), forward.to_owned(), "exact"),
        (
            write.to_owned(),
            format!("{forward}\ndef reset(self, items): pass"),
            "heuristic",
        ),
    ];
    for (body, direct, tier) in cases {
        let body = body.replace('\n', "\n    ");
        let direct = direct.replace('\n', "\n    ");
        let source = format!(
            r#"import sys
from functools import cached_property
from typing import overload

from vendor import default


class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.items)

    {body}


class Direct(Base):
    {direct}

    def show(self):
        return self.size
"#
        );
        p.write("m.py", &source);
        let ds = diagnostics(&p, &["--select", "MUT111"]);
        assert_eq!(ds.len(), 1, "{source}\n{ds:#?}");
        assert_eq!(ds[0]["qualname"], "Direct.show");
        assert_eq!(ds[0]["certainty"], tier, "{source}\n{ds:#?}");
    }
}

/// Two stores that a path query ran out of budget to check cannot prove the absence
/// of a replacement. The original writer can support only a heuristic report.
#[test]
fn a_writer_after_the_class_path_budget_is_uncertain() {
    let p = Project::new("mut111_writer_past_budget");
    let mut module = String::from(
        r#"import os
from functools import cached_property

FLAG = os.environ.get("FLAG")

class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.items)

    def reset(self, items):
        self.items = items

class Mixin:
"#,
    );
    for name in (0..512)
        .map(|i| format!("attr{i}"))
        .chain(["reset".to_owned()])
    {
        module.push_str(&format!(
            "    if FLAG:\n        {name} = 0\n    else:\n        {name} = 1\n"
        ));
    }
    module.push_str("\nclass Thing(Mixin, Base):\n    def show(self):\n        return self.size\n");
    p.write("m.py", &module);
    let ds = diagnostics(&p, &["--select", "MUT111"]);
    assert_eq!(ds.len(), 1, "{ds:#?}");
    assert_eq!(ds[0]["qualname"], "Thing.show");
    assert_eq!(ds[0]["certainty"], "heuristic");
}

/// A cached property and an intervening property must both run for a read to
/// reach the writer. Two replacements on the same arm can both be absent.
#[test]
fn a_mixin_can_cut_the_getters_chain_on_either_arm() {
    let p = Project::new("mut111_alternative_replacements");
    let source = r#"import os
from functools import cached_property

FLAG = os.environ.get("FLAG")


class Base:
    def __init__(self, items):
        self.items = items

    @cached_property
    def size(self):
        return len(self.key)

    @property
    def key(self):
        return self.items


class Split:
    if FLAG:
        size = 0
    else:
        key = "fixed"


class OtherOrder:
    if FLAG:
        key = "fixed"
    else:
        size = 0


class Together:
    if FLAG:
        key = "fixed"
        size = 0


class First(Split, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Second(OtherOrder, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Third(Together, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Nearer(Split, Base):
    @property
    def key(self):
        return self.items

    def reset(self, items):
        self.items = items

    def show(self):
        return self.size
"#;
    p.write("m.py", source);
    let ds = diagnostics(&p, &["--select", "MUT101,MUT111"]);
    let functions: Vec<_> = ds.iter().map(|d| d["qualname"].as_str().unwrap()).collect();
    assert_eq!(
        functions,
        ["Third.reset", "Third.show", "Nearer.reset", "Nearer.show"],
        "{ds:#?}"
    );
}

/// A `super()` lookup bypasses an earlier mixin. A dataclass can discard a field
/// declaration and a subclass can reinstall a getter before the mixin.
#[test]
fn only_a_binding_on_the_lookup_path_can_cut_a_getter_chain() {
    let p = Project::new("mut111_getter_lookup");
    p.write(
        "chain.py",
        r#"import os
from dataclasses import dataclass, field
from functools import cached_property

FLAG = os.environ.get("FLAG")


class Parent:
    def __init__(self, items):
        self.items = items

    @property
    def key(self):
        return self.items


class Base(Parent):
    @cached_property
    def size(self):
        return len(self.key)


class Beyond(Parent):
    @cached_property
    def size(self):
        return len(super().key)


class Split:
    if FLAG:
        size = 0
    else:
        key = "fixed"


@dataclass(init=False)
class Removed:
    if FLAG:
        size: int = field(init=False)
    else:
        key = "fixed"


@dataclass(init=False)
class Kept:
    if FLAG:
        size: int = field(init=False, default=0)
    else:
        key = "fixed"


class First(Split, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Child(Split, Beyond):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Gone(Removed, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Bound(Kept, Base):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Fixed:
    key = "fixed"


class Later(Beyond, Fixed, Parent):
    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Outer(Parent):
    @cached_property
    def size(self):
        return len(self.term)

    @property
    def term(self):
        return "fixed"

    def reset(self, items):
        self.items = items

    def show(self):
        return self.size


class Inner(Outer):
    @property
    def term(self):
        return super().key
"#,
    );
    let functions = || {
        diagnostics(&p, &["--select", "MUT101,MUT111"])
            .into_iter()
            .map(|d| d["qualname"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        functions(),
        [
            "Child.reset",
            "Child.show",
            "Gone.reset",
            "Gone.show",
            "Outer.reset",
            "Outer.show"
        ]
    );
    p.write(
        "back.py",
        "from chain import First, Base\n\n\nclass Restored(First):\n    size = Base.size\n",
    );
    assert_eq!(
        functions(),
        [
            "First.reset",
            "First.show",
            "Child.reset",
            "Child.show",
            "Gone.reset",
            "Gone.show",
            "Outer.reset",
            "Outer.show"
        ]
    );
}

/// A mixin's reader of a cached property whose getter reaches `self.kwargs` only through the
/// `model` cached property of one subclass of the view (`EditTask`). The view names
/// `model = None`.
const FAMILY_VIEWS: &str = r#"from functools import cached_property


class Library:
    def get_object(self):
        return self.kwargs["pk"]

    def get_available_actions(self):
        return []


class PermissionChecked:
    @cached_property
    def permission_policy(self):
        return getattr(self, "model", None) and str(self.model)


class EditView(PermissionChecked, Library):
    model = None

    def __init__(self, **kwargs):
        self.kwargs = kwargs

    def get_object(self):
        self.kwargs["pk"] = str(self.kwargs["pk"])
        return super().get_object()


class OptionalFeatures:
    def get_available_actions(self):
        actions = [*super().get_available_actions()]
        if self.permission_policy:
            actions.append("publish")
        return actions


class SnippetEdit(OptionalFeatures, EditView):
    pass


class EditTask(EditView):
    @cached_property
    def model(self):
        return type(self.get_object())
"#;

const FAMILY_TASK_FEATURES: &str = r#"from pkg.views import EditTask, OptionalFeatures


class TaskFeatures(OptionalFeatures, EditTask):
    pass
"#;

/// A reader runs on the instances of its class and of its subclasses, and the getter it reads
/// reaches a write's attribute there only through the definitions their MRO finds. The mixin's
/// reader runs only on a `SnippetEdit`, whose `model` is `None`, so `permission_policy` never
/// reads `self.kwargs` for it, although it does on an `EditTask`, where the writer is reported.
/// A class in another module mixing the reader into `EditTask` makes it a report.
#[test]
fn a_reader_is_reported_only_for_the_classes_running_it() {
    let p = Project::new("mut111_reader_classes");
    p.write("pkg/__init__.py", "")
        .write("pkg/views.py", FAMILY_VIEWS);
    let rows = |p: &Project| {
        let (code, stdout, stderr) =
            p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        (stdout.lines())
            .filter(|l| l.contains(": MUT1"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let writer_rows = [
        "pkg/views.py:15:16: MUT111 [warning, heuristic] `PermissionChecked.permission_policy` reads `model`, which `EditView.get_object` can leave stale",
        "pkg/views.py:25:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `model`, without invalidating it",
        "pkg/views.py:25:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `permission_policy`, without invalidating it",
    ];
    assert_eq!(rows(&p), writer_rows);
    p.write("pkg/tasks.py", FAMILY_TASK_FEATURES);
    let mut with_reader = writer_rows.to_vec();
    with_reader.push(
        "pkg/views.py:32:12: MUT111 [warning, heuristic] `OptionalFeatures.get_available_actions` reads `permission_policy`, which `EditView.get_object` can leave stale",
    );
    assert_eq!(rows(&p), with_reader);
}

/// A mixin overriding the method a cached property calls and running the base's through
/// `super()`: a `def` before the base definition is no value replacing it, so the property still
/// reads `items` on a `View`.
const SUPER_MIXIN_VIEWS: &str = r#"from functools import cached_property


class BaseView:
    def __init__(self, items):
        self.items = items

    @cached_property
    def queryset(self):
        return self.get_queryset()

    def get_queryset(self):
        return list(self.items)


class FilterMixin:
    def get_queryset(self):
        return [i for i in super().get_queryset() if i]


class View(FilterMixin, BaseView):
    def set_items(self, items):
        self.items = items
"#;

/// A reader that the only subclass reaching the written attribute replaces without `super()`:
/// it runs only on an `EditView`, whose `model` is `None`.
const REPLACED_READER_VIEWS: &str = r#"from functools import cached_property


class PermissionChecked:
    @cached_property
    def permission_policy(self):
        return getattr(self, "model", None) and str(self.model)


class EditView(PermissionChecked):
    model = None

    def __init__(self, **kwargs):
        self.kwargs = kwargs

    def get_object(self):
        self.kwargs["pk"] = 1
        return self.kwargs

    def get_available_actions(self):
        return ["publish"] if self.permission_policy else []


class EditTask(EditView):
    @cached_property
    def model(self):
        return type(self.get_object())

    def get_available_actions(self):
        return []
"#;

/// The getter's reads on a reader's class follow the definitions that class's MRO finds: a
/// mixin's `def` calling `super()` keeps the base definition's reads (`MUT101` at
/// `View.set_items`), and a reader that `EditTask` replaces is checked against `EditView` alone,
/// where `permission_policy` never reads `self.kwargs`.
#[test]
fn a_getter_reads_what_each_class_running_the_reader_finds() {
    let p = Project::new("mut111_reads_per_class");
    p.write("pkg/__init__.py", "")
        .write("pkg/filtered.py", SUPER_MIXIN_VIEWS)
        .write("pkg/replaced.py", REPLACED_READER_VIEWS);
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/filtered.py:23:9: MUT101 [warning, heuristic] `View.set_items` rebinds `self.items`, read by `@cached_property` `queryset`, without invalidating it",
            "pkg/replaced.py:7:16: MUT111 [warning, heuristic] `PermissionChecked.permission_policy` reads `model`, which `EditView.get_object` can leave stale",
            "pkg/replaced.py:17:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `model`, without invalidating it",
            "pkg/replaced.py:17:9: MUT101 [warning, heuristic] `EditView.get_object` mutates `self.kwargs`, read by `@cached_property` `permission_policy`, without invalidating it",
        ],
        "{stdout}"
    );
}

const INSTALLING_HELPERS: &str = r#"class Source:
    def read(self):
        return self.source


class Blank:
    def read(self):
        return []
"#;

/// A base installs a method of another class under another name (`fetch = Source.read`), and a
/// cached property of its subclass calls it on `self`.
const INSTALLING_HOLDERS: &str = r#"from functools import cached_property

from pkg.helpers import Blank, Source


class Fetching:
    fetch = Source.read


class Holder(Fetching):
    def __init__(self, source):
        self.source = source

    @cached_property
    def size(self):
        return len(self.fetch())

    def set_source(self, source):
        self.source = source


class BlankFetching:
    fetch = Blank.read


class BlankHolder(BlankFetching):
    def __init__(self, source):
        self.source = source

    @cached_property
    def size(self):
        return len(self.fetch())

    def set_source(self, source):
        self.source = source


def show(holder: Holder) -> int:
    return holder.size


def show_blank(holder: BlankHolder) -> int:
    return holder.size
"#;

/// A reader's getter reads what a method a base installs under another name reads
/// (`fetch = Source.read`): the base binds no name the `self` calls name, and still decides what
/// the getter runs on the reader's class, so `show` is reported after `Holder.set_source`. The
/// method `BlankFetching` installs reads nothing, so `show_blank` is not.
#[test]
fn a_getter_reads_through_a_method_a_base_installs_under_another_name() {
    let p = Project::new("mut111_installed_under_another_name");
    p.write("pkg/__init__.py", "")
        .write("pkg/helpers.py", INSTALLING_HELPERS)
        .write("pkg/holders.py", INSTALLING_HOLDERS);
    let (code, stdout, stderr) =
        p.check(&["--select", "MUT101,MUT111", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/holders.py:19:9: MUT101 [error] `Holder.set_source` rebinds `self.source`, read by `@cached_property` `size`, without invalidating it",
            "pkg/holders.py:39:12: MUT111 [error] `show` reads `size`, which `Holder.set_source` can leave stale",
        ],
        "{stdout}"
    );
}

/// A class installs one method under two names, and a subclass binds the other name to a value.
const TWO_NAMES_HOLDERS: &str = r#"from functools import cached_property

from pkg.helpers import Source


class Holder:
    a = Source.read
    read = Source.read

    def __init__(self, source: list[int]) -> None:
        self.source = source

    @cached_property
    def size(self) -> int:
        return len(self.read())


class Sub(Holder):
    a = None

    def set_source(self, source: list[int]) -> None:
        self.source = source
"#;

/// A class attribute replaces a definition only under the name it binds: `Sub` binds `a`, and
/// `self.read()` still runs `Source.read`, which `Holder` installs under both names, so the
/// write in `Sub` is reported.
#[test]
fn a_class_attribute_replaces_an_installed_method_only_under_its_own_name() {
    let p = Project::new("mut101_installed_under_two_names");
    p.write("pkg/__init__.py", "")
        .write("pkg/helpers.py", INSTALLING_HELPERS)
        .write("pkg/holders.py", TWO_NAMES_HOLDERS);
    let (code, stdout, stderr) = p.check(&["--select", "MUT101", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout.lines().filter(|l| l.contains(": MUT1")).collect();
    assert_eq!(
        reports,
        [
            "pkg/holders.py:22:9: MUT101 [error] `Sub.set_source` rebinds `self.source`, read by `@cached_property` `size`, without invalidating it",
        ],
        "{stdout}"
    );
}
