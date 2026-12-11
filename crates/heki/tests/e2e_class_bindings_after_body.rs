//! What a class binds after its body, for the code that asks: a store on a model's class object
//! under a name heki cannot read replaces its manager for the lookups through it, and a test
//! module's store of `__new__` on a class counts only for the code of test modules.

mod common;

use common::Project;
use serde_json::Value;

/// `(path, line, rule with its tier)` of every diagnostic of `heki check` with `rules` selected.
fn reports(p: &Project, rules: &str) -> Vec<(String, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            let code = d["rule_code"].as_str().unwrap();
            let code = match d["certainty"].as_str() {
                Some("heuristic") => format!("{code} [heuristic]"),
                _ => code.to_owned(),
            };
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                code,
            )
        })
        .collect()
}

const MODELS: &str = "from django.db import models\n\n\nclass Stream(models.Model):\n    pass\n\n\nclass Other(models.Model):\n    pass\n";

const ROWS: &str = "from app.models import Stream\n\n\ndef per_item(ids: list[int]) -> None:\n    for i in ids:\n        Stream.objects.count()\n";

/// A store under a name heki cannot read on the class object of a model, at module level or in
/// a function, may replace its manager: the queries through `Stream.objects` are no longer
/// known. One on an instance, on another class, or in a test module leaves production code's
/// lookups as the class body binds them.
#[test]
fn a_store_under_a_name_heki_cannot_read_on_a_class_object_opens_its_lookups() {
    let exact = vec![("app/rows.py".to_owned(), 6, "EFF103".to_owned())];
    let cases: &[(&str, &str, &str, bool)] = &[
        (
            "in_a_function",
            "app/patch.py",
            "from app.models import Stream\n\n\ndef install(name: str, value: object) -> None:\n    setattr(Stream, name, value)\n",
            false,
        ),
        (
            "at_module_level",
            "app/patch.py",
            "import os\n\nfrom app.models import Stream\n\nsetattr(Stream, os.environ[\"NAME\"], object())\n",
            false,
        ),
        (
            "in_a_class_method",
            "app/patch.py",
            "from app.models import Stream\n\n\nclass Installer(Stream):\n    class Meta:\n        proxy = True\n\n    @classmethod\n    def install(cls, name: str, value: object) -> None:\n        setattr(Stream, name, value)\n",
            false,
        ),
        (
            "through_cls_of_a_hook_that_gets_the_class",
            "app/models.py",
            "from django.db import models\n\n\nclass Stream(models.Model):\n    def __init_subclass__(cls, name: str = \"x\", **kw: object) -> None:\n        setattr(cls, name, object())\n\n\nclass Other(models.Model):\n    pass\n",
            false,
        ),
        (
            "through_a_union_of_class_objects",
            "app/patch.py",
            "from app.models import Other, Stream\n\n\ndef install(flag: bool, name: str, value: object) -> None:\n    klass = Stream if flag else Other\n    setattr(klass, name, value)\n",
            false,
        ),
        (
            "on_an_instance",
            "app/patch.py",
            "from app.models import Stream\n\n\ndef install(name: str, value: object) -> None:\n    setattr(Stream(), name, value)\n",
            true,
        ),
        (
            "on_another_class",
            "app/patch.py",
            "from app.models import Other\n\n\ndef install(name: str, value: object) -> None:\n    setattr(Other, name, value)\n",
            true,
        ),
        (
            "in_a_test_module",
            "tests/conftest.py",
            "from app.models import Stream\n\n\ndef install(name: str, value: object) -> None:\n    setattr(Stream, name, value)\n",
            true,
        ),
    ];
    for (name, path, patch, kept) in cases {
        let p = Project::new(&format!("class_unnamed_store_{name}"));
        p.write("app/__init__.py", "");
        p.write("app/models.py", MODELS);
        p.write("app/rows.py", ROWS);
        assert_eq!(reports(&p, "EFF103"), exact, "{name}: before the store");
        p.write(path, patch);
        let expected = if *kept { exact.clone() } else { Vec::new() };
        assert_eq!(reports(&p, "EFF103"), expected, "{name}");
    }
}

const NODE: &str = "REGISTRY: list[object] = []\n\n\nclass Node:\n    def __init__(self) -> None:\n        self.flag = False\n";

const NEW_STORE: &str = "from pkg.model import REGISTRY, Node\n\n\ndef _reuse(cls):\n    return REGISTRY[0]\n\n\nNode.__new__ = staticmethod(_reuse)\n";

const BUILD: &str = "from pkg.model import Node\n\n\ndef make() -> Node:\n    n = Node()\n    n.flag = True\n    return n\n";

const OWNERS: &str = "[[write-owners]]\nname = \"flag\"\ntargets = [\"pkg.model.Node.flag\"]\nallowed-writers = [\"pkg.model.Node.__init__\"]\nfresh-objects = \"allow\"\n";

/// `(path, line)` of each `MUT201` report.
type Reported = &'static [(&'static str, u64)];

/// A `__new__` a test module stores on a class runs only under the test runner: production code
/// keeps the new object its call makes, the code of test modules may get an existing one. The
/// same store in production code makes every call one that may reuse an instance.
#[test]
fn a_test_modules_store_of_new_counts_for_test_code_alone() {
    let cases: &[(&str, &str, Reported)] = &[
        (
            "in_a_test_module",
            "tests/conftest.py",
            &[("tests/test_build.py", 6)],
        ),
        (
            "in_production_code",
            "pkg/patch.py",
            &[("pkg/build.py", 6), ("tests/test_build.py", 6)],
        ),
    ];
    for (name, path, reported) in cases {
        let p = Project::new(&format!("class_new_store_{name}"));
        p.write("heki.toml", OWNERS);
        p.write("pkg/__init__.py", "");
        p.write("pkg/model.py", NODE);
        p.write("pkg/build.py", BUILD);
        p.write("tests/__init__.py", "");
        p.write("tests/test_build.py", BUILD);
        assert_eq!(reports(&p, "MUT201"), vec![], "{name}: before the store");
        p.write(path, NEW_STORE);
        let expected: Vec<_> = (reported.iter())
            .map(|(path, line)| ((*path).to_owned(), *line, "MUT201 [heuristic]".to_owned()))
            .collect();
        assert_eq!(reports(&p, "MUT201"), expected, "{name}");
    }
}
