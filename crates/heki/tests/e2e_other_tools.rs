//! The contracts of import-linter that `heki recommend` and `heki init` convert to
//! `[[import-boundaries]]`. Each small project has the verdict of import-linter 2.18 beside it
//! (`lint-imports` exited with 0, `KEPT`, or with 1, `BROKEN`), and what heki makes of the
//! contract.

mod common;
#[path = "other_tools/layers.rs"]
mod layers;
#[path = "other_tools/tach.rs"]
mod tach;

use common::Project;
use serde_json::{Value, json};

/// What `heki recommend` says of the converted contract, which `heki check` agrees with.
#[derive(Debug, PartialEq)]
enum Heki {
    Holds,
    Crossed,
    /// Not converted, for this reason.
    Left(&'static str),
}
use Heki::{Crossed, Holds, Left};

const KEPT: bool = true;
const BROKEN: bool = false;

/// The files every small project has: three packages below `app`.
const PLAIN: [(&str, &str); 5] = [
    ("app/__init__.py", ""),
    ("app/domain/__init__.py", ""),
    ("app/web/__init__.py", ""),
    ("app/web/views.py", "X = 1\n"),
    ("app/shared/__init__.py", ""),
];

/// `app.domain` may not reach `app.web`.
const FORBIDDEN: &str =
    "type = forbidden\nsource_modules = app.domain\nforbidden_modules = app.web\n";
/// Only `app.shared` may import `app.web`.
const PROTECTED: &str =
    "type = protected\nprotected_modules = app.web\nallowed_importers = app.shared\n";

const ONE_IMPORT: (&str, &str) = ("app/domain/a.py", "import app.web.views\n");
/// `app.domain.a` reaches `app.web.views` through `app.shared.u`.
const CHAIN: [(&str, &str); 2] = [
    ("app/domain/a.py", "import app.shared.u\n"),
    ("app/shared/u.py", "import app.web.views\n"),
];
const FOR_CHECKERS: &str =
    "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import app.web.views\n";

/// A `.importlinter` with one contract named `c`, and the options `session` of the tool.
fn linter(session: &str, contract: &str) -> String {
    format!(
        "[importlinter]\nroot_package = app\n{session}\n[importlinter:contract:c]\nname = c\n\
         {contract}"
    )
}

fn project(name: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    for (path, text) in PLAIN.iter().chain(files) {
        p.write(path, text);
    }
    p
}

/// What `heki recommend` reports. In a project heki does not configure yet, `heki check` has
/// nothing to say after `heki init` enables what holds.
fn recommended(p: &Project) -> Value {
    let (code, out, err) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{out}{err}");
    let config = p.dir.join("heki.toml");
    if !config.exists() {
        let (code, _, init) = p.heki(&["init", "--yes", "--contracts", "high"]);
        assert_eq!(code, 0, "{init}");
        let (code, check, err) = p.heki(&["check"]);
        assert_eq!(code, 0, "{}\n{check}{err}", p.read("heki.toml"));
        std::fs::remove_file(config).unwrap();
    }
    serde_json::from_str(&out).unwrap()
}

/// The converted contracts of a report.
fn converted(report: &Value) -> Vec<&Value> {
    (report["import_walls"]["walls"].as_array().unwrap().iter())
        .filter(|w| w["form"] == "converted")
        .collect()
}

/// What heki makes of the one contract of the project, and the first table it writes for it. The
/// tables alone, as the configuration, give `heki check` the same verdict.
fn judged(p: &Project) -> (Heki, Value) {
    let report = recommended(p);
    let tool = &report["other_tool"];
    assert_eq!(
        (&tool["contracts"], &tool["tool"]),
        (&json!(1), &json!("import-linter"))
    );
    if let [left] = tool["not_converted"].as_array().unwrap().as_slice() {
        let why = left["why"].as_str().unwrap().to_owned();
        return (Left(why.leak()), Value::Null);
    }
    let walls = converted(&report);
    assert!(!walls.is_empty(), "{report:#}");
    let holds = walls.iter().all(|wall| wall["crossings"] == json!([]));
    let tables: String = walls.iter().map(|w| w["toml"].as_str().unwrap()).collect();
    p.write("pyproject.toml", &tables);
    let (code, out, err) = p.check(&["--select", "IMP201"]);
    assert_eq!(code, i32::from(!holds), "{tables}\n{out}{err}");
    (
        if holds { Holds } else { Crossed },
        walls[0]["entry"].clone(),
    )
}

/// A small project: its name, its files beside [`PLAIN`], the options of the tool, its contract,
/// the verdict of import-linter, and what heki makes of it.
type Small<'a> = (
    &'a str,
    &'a [(&'a str, &'a str)],
    &'a str,
    &'a str,
    bool,
    Heki,
);

fn check_all(group: &str, projects: &[Small]) {
    for (name, files, session, contract, kept, heki) in projects {
        let p = project(&format!("other_tools_{group}_{name}"), files);
        p.write(".importlinter", &linter(session, contract));
        let (found, _) = judged(&p);
        assert_eq!(found, *heki, "{name}, which import-linter kept: {kept}");
    }
}

#[test]
fn forbidden_contracts_follow_every_chain() {
    let direct = format!("{FORBIDDEN}allow_indirect_imports = True\n");
    check_all(
        "forbidden",
        &[
            ("direct", &[ONE_IMPORT], "", FORBIDDEN, BROKEN, Crossed),
            ("chain", &CHAIN, "", FORBIDDEN, BROKEN, Crossed),
            ("chain_direct_only", &CHAIN, "", &direct, KEPT, Holds),
            (
                "in_function",
                &[("app/domain/a.py", "def f():\n    import app.web.views\n")],
                "",
                FORBIDDEN,
                BROKEN,
                Crossed,
            ),
            (
                "from_package",
                &[("app/domain/a.py", "from app import web\n")],
                "",
                FORBIDDEN,
                BROKEN,
                Crossed,
            ),
            (
                "relative",
                &[("app/domain/a.py", "from ..web import views\n")],
                "",
                FORBIDDEN,
                BROKEN,
                Crossed,
            ),
            (
                "external",
                &[("app/domain/a.py", "import sqlite3.dbapi2\n")],
                "include_external_packages = True\n",
                "type = forbidden\nsource_modules = app.domain\nforbidden_modules = sqlite3\n",
                BROKEN,
                Crossed,
            ),
        ],
    );
}

#[test]
fn heki_reports_the_imports_that_import_linter_does_not_follow() {
    check_all(
        "more",
        &[
            // Importing `app.models.base` runs `app/models/__init__.py` first.
            (
                "parent_init",
                &[
                    ("app/domain/a.py", "import app.models.base\n"),
                    ("app/models/__init__.py", "from app.web.views import X\n"),
                    ("app/models/base.py", "Y = 1\n"),
                ],
                "",
                FORBIDDEN,
                KEPT,
                Crossed,
            ),
            (
                "sibling_init",
                &[
                    ("app/domain/a.py", "import app.shared.u\n"),
                    ("app/shared/__init__.py", "import app.web.views\n"),
                    ("app/shared/u.py", ""),
                ],
                "",
                FORBIDDEN,
                KEPT,
                Crossed,
            ),
            (
                "importlib",
                &[(
                    "app/domain/a.py",
                    "import importlib\nm = importlib.import_module('app.web.views')\n",
                )],
                "",
                FORBIDDEN,
                KEPT,
                Crossed,
            ),
            // import-linter reads the root packages alone.
            (
                "chain_outside_root",
                &[
                    ("app/domain/a.py", "import helper\n"),
                    ("helper.py", "import app.web.views\n"),
                ],
                "",
                FORBIDDEN,
                KEPT,
                Crossed,
            ),
            // The chain leaves the package that is both a source and forbidden, and comes back.
            (
                "out_and_back",
                &[
                    ("app/domain/a.py", "import app.shared.u\n"),
                    ("app/shared/u.py", "import app.domain.b\n"),
                    ("app/domain/b.py", ""),
                ],
                "",
                "type = forbidden\nsource_modules =\n    app.domain\n    app.web\n\
                 forbidden_modules = app.domain\n",
                KEPT,
                Crossed,
            ),
        ],
    );
}

#[test]
fn type_checking_imports_count_unless_the_file_excludes_them() {
    let checked = [("app/domain/a.py", FOR_CHECKERS)];
    let mid_chain = [
        ("app/domain/a.py", "import app.shared.u\n"),
        ("app/shared/u.py", FOR_CHECKERS),
    ];
    let excluded = "exclude_type_checking_imports = True\n";
    check_all(
        "type_checking",
        &[
            ("report", &checked, "", FORBIDDEN, BROKEN, Crossed),
            ("excluded", &checked, excluded, FORBIDDEN, KEPT, Holds),
            ("mid_chain", &mid_chain, "", FORBIDDEN, BROKEN, Crossed),
        ],
    );
}

#[test]
fn an_overlap_of_source_and_forbidden_may_import_itself() {
    let inside = "type = forbidden\nsource_modules = app\nforbidden_modules = app.web\n";
    let below = "type = forbidden\nsource_modules = app.web.inner\nforbidden_modules = app.web\n";
    let inner = [
        ("app/web/inner/__init__.py", ""),
        ("app/web/inner/c.py", "import app.web.views\n"),
    ];
    let itself = [
        ("app/web/inner/__init__.py", ""),
        ("app/web/inner/c.py", "import app.web.inner\n"),
    ];
    check_all(
        "overlap",
        &[
            (
                "inside",
                &[("app/web/b.py", "import app.web.views\n")],
                "",
                inside,
                KEPT,
                Holds,
            ),
            ("outside", &[ONE_IMPORT], "", inside, BROKEN, Crossed),
            ("source_below", &inner, "", below, BROKEN, Crossed),
            ("source_itself", &itself, "", below, KEPT, Holds),
            (
                "nested",
                &inner,
                "",
                "type = forbidden\nsource_modules =\n    app\n    app.web.inner\n\
                 forbidden_modules = app.web\n",
                BROKEN,
                Left("`app.web.inner` is inside `app.web`"),
            ),
        ],
    );
}

#[test]
fn as_packages_names_the_modules_alone() {
    let contract = "type = forbidden\nsource_modules = app.domain.a\nforbidden_modules = app.web\n\
                    as_packages = False\n";
    let direct = format!("{contract}allow_indirect_imports = True\n");
    let package = [("app/domain/a.py", "import app.web\n")];
    // A package outside the roots is one module to import-linter, also when heki has its files.
    let external = direct.replace("app.web", "lib");
    let session = "include_external_packages = True\n";
    let lib = |imported| {
        let importer = ("app/domain/a.py", imported);
        [importer, ("lib/__init__.py", ""), ("lib/views.py", "")]
    };
    let (below, beside) = (lib("import lib.views\n"), lib("import lib2\n"));
    check_all(
        "alone",
        &[
            ("external", &below, session, &external, BROKEN, Crossed),
            ("beside", &beside, session, &external, KEPT, Holds),
            // `import app.web.views` runs `app/web/__init__.py`, the module the contract names.
            ("below", &[ONE_IMPORT], "", contract, KEPT, Crossed),
            ("below_direct", &[ONE_IMPORT], "", &direct, KEPT, Holds),
            ("package", &package, "", contract, BROKEN, Crossed),
            (
                "gone",
                &[],
                "",
                contract,
                BROKEN,
                Left(
                    "`importers` entry `app.domain.a.*` of import-boundaries `c` names no module in \
                     the analyzed files",
                ),
            ),
        ],
    );
    let p = project("other_tools_alone_table", &package);
    p.write(".importlinter", &linter("", contract));
    assert_eq!(
        judged(&p).1,
        json!({
            "name": "c",
            "importers": ["app.domain.a.*"],
            "forbid-imports": ["app.web.__init__"],
            "type-checking": "report",
            "reach": "all",
        })
    );
    // Of a package alone, the contract judges one module, not those below it.
    let code = ("app/domain/__init__.py", "X = 1\n");
    let p = project("other_tools_alone_package", &[package[0], code]);
    let of_package = contract.replace("app.domain.a", "app.domain");
    p.write(".importlinter", &linter("", &of_package));
    let report = recommended(&p);
    let wall = converted(&report)[0];
    assert_eq!(
        (&wall["entry"]["importers"], &wall["modules"]),
        (&json!(["app.domain.__init__"]), &json!(1))
    );
}

#[test]
fn ignored_imports_are_exclude_pairs() {
    let ignores = |import: &str| format!("{FORBIDDEN}ignore_imports = {import}\n");
    let direct = ignores("app.domain.a -> app.web.views");
    let mid_chain = ignores("app.shared.u -> app.web.views");
    let second_way = [
        CHAIN[0],
        (
            "app/shared/u.py",
            "import app.web.views\nimport app.shared.v\n",
        ),
        ("app/shared/v.py", "import app.web.views\n"),
    ];
    let other_line = [
        (
            "app/domain/a.py",
            "from app.web import views\nimport app.web.forms\n",
        ),
        ("app/web/forms.py", ""),
    ];
    check_all(
        "ignored",
        &[
            ("direct", &[ONE_IMPORT], "", &direct, KEPT, Holds),
            ("mid_chain", &CHAIN, "", &mid_chain, KEPT, Holds),
            ("second_way", &second_way, "", &mid_chain, BROKEN, Crossed),
            (
                "from_name",
                &[("app/domain/a.py", "from app.web.views import X\n")],
                "",
                &direct,
                KEPT,
                Holds,
            ),
            (
                "from_package",
                &[("app/domain/a.py", "from app.web import views\n")],
                "",
                &direct,
                KEPT,
                Holds,
            ),
            ("other_line", &other_line, "", &direct, BROKEN, Crossed),
            // The table says so in a comment and does not ask for the import any more.
            (
                "gone",
                &[("app/domain/a.py", "")],
                "",
                &direct,
                BROKEN,
                Holds,
            ),
            (
                "external",
                &[("app/domain/a.py", "import sqlite3.dbapi2\n")],
                "include_external_packages = True\n",
                "type = forbidden\nsource_modules = app.domain\nforbidden_modules = sqlite3\n\
                 ignored_imports = app.domain.a -> sqlite3\n",
                KEPT,
                Holds,
            ),
            (
                "no_arrow",
                &[ONE_IMPORT],
                "",
                &ignores("app.domain.a"),
                BROKEN,
                Left("`app.domain.a` names no import"),
            ),
        ],
    );
}

/// heki's `*` takes any number of segments, so a table names at least what the contract does.
#[test]
fn a_wildcard_forbids_at_least_what_it_did() {
    let deep = |import: &'static str| {
        [
            ("app/domain/a.py", import),
            ("app/x/__init__.py", ""),
            ("app/x/internal.py", ""),
            ("app/x/y/__init__.py", ""),
            ("app/x/y/internal.py", ""),
        ]
    };
    let one_deep = deep("import app.x.internal\n");
    let two_deep = deep("import app.x.y.internal\n");
    let forbids = |modules: &str| {
        format!("type = forbidden\nsource_modules = app.domain\nforbidden_modules = {modules}\n")
    };
    let from = |sources: &str| {
        format!("type = forbidden\nsource_modules = {sources}\nforbidden_modules = app.web\n")
    };
    let within = ("app/web/forms.py", "import app.web.views\n");
    let a_name = [
        ("app/web/__init__.py", "def f(): ...\n"),
        ("app/domain/a.py", "from app.web import f\n"),
    ];
    check_all(
        "wildcard",
        &[
            (
                "one_segment",
                &one_deep,
                "",
                &forbids("app.*.internal"),
                BROKEN,
                Crossed,
            ),
            (
                "two_segments",
                &two_deep,
                "",
                &forbids("app.*.internal"),
                KEPT,
                Crossed,
            ),
            (
                "any_segments",
                &two_deep,
                "",
                &forbids("app.**.internal"),
                BROKEN,
                Crossed,
            ),
            (
                "below",
                &[ONE_IMPORT],
                "",
                &forbids("app.web.**"),
                BROKEN,
                Crossed,
            ),
            (
                "not_itself",
                &[("app/domain/a.py", "import app.web\n")],
                "",
                &forbids("app.web.**"),
                KEPT,
                Holds,
            ),
            // The pattern names what `app/web/__init__.py` defines too.
            ("a_name", &a_name, "", &forbids("app.web.**"), KEPT, Crossed),
            (
                "sources",
                &[ONE_IMPORT],
                "",
                &from("app.*"),
                BROKEN,
                Crossed,
            ),
            ("overlap", &[within], "", &from("app.*"), KEPT, Holds),
            (
                "nested",
                &[within],
                "",
                &from("app.**"),
                BROKEN,
                Left("`app.web.forms` is inside `app.web`"),
            ),
            (
                "part_of_a_segment",
                &[],
                "",
                &from("app.do*"),
                BROKEN,
                Left("`app.do*` names no module"),
            ),
            (
                "protected",
                &[ONE_IMPORT],
                "",
                "type = protected\nprotected_modules = app.web.*\n\
                 allowed_importers = app.domain.**\n",
                KEPT,
                Holds,
            ),
            (
                "protected_from_each_other",
                &[within],
                "",
                "type = protected\nprotected_modules = app.web.*\n\
                 allowed_importers = app.*.a\n",
                BROKEN,
                Crossed,
            ),
            (
                "protected_from_a_deeper_one",
                &deep("import app.web.views\n"),
                "",
                "type = protected\nprotected_modules = app.*.views\n\
                 allowed_importers = app.x.*\n",
                BROKEN,
                Crossed,
            ),
        ],
    );
}

/// What an `exclude` accepts is never more than the contract does.
#[test]
fn a_wildcard_accepts_what_it_did_and_no_more() {
    let files = [
        ONE_IMPORT,
        ("app/domain/deep/__init__.py", ""),
        ("app/domain/deep/b.py", "import app.web.views\n"),
    ];
    let pairs = |sides: &[[&str; 2]]| {
        let pair = |[from, to]: &[&str; 2]| json!({ "importer": from, "imported": to });
        json!(sides.iter().map(pair).collect::<Vec<_>>())
    };
    let (a, deep, b) = (
        "app.domain.a.*",
        "app.domain.deep.__init__",
        "app.domain.deep.b.*",
    );
    let views = "app.web.views.*";
    for (name, ignored, heki, exclude, unused) in [
        (
            "one_segment",
            "app.domain.* -> app.web.views",
            Crossed,
            pairs(&[[a, views], [deep, views]]),
            Value::Null,
        ),
        (
            "below",
            "app.domain.** -> app.web.**",
            Holds,
            pairs(&[["app.domain.?*", views]]),
            json!("error"),
        ),
        (
            "inner",
            "app.**.b -> app.**.views",
            Crossed,
            pairs(&[["app.*.b", views]]),
            json!("error"),
        ),
        (
            "two_segments",
            "app.*.*.b -> **",
            Crossed,
            pairs(&[[b, "*"]]),
            json!("error"),
        ),
    ] {
        let p = project(&format!("other_tools_wild_ignored_{name}"), &files);
        let contract = format!("{FORBIDDEN}ignored_imports = {ignored}\n");
        p.write(".importlinter", &linter("", &contract));
        let (found, entry) = judged(&p);
        assert_eq!(
            (&found, &entry["exclude"], &entry["unused-allowances"]),
            (&heki, &exclude, &unused),
            "{name}"
        );
    }

    // `app.web.**` is no import of `app.web` itself.
    let contract = format!("{FORBIDDEN}ignored_imports = app.domain.a -> app.web.**\n");
    let from = ("app/domain/a.py", "from app.web import f\n");
    let p = project(
        "other_tools_wild_ignored_name",
        &[from, ("app/web/__init__.py", "def f(): ...\n")],
    );
    p.write(".importlinter", &linter("", &contract));
    assert_eq!(judged(&p).0, Crossed);

    // The importers below a package are one pattern, and those of one segment are written out.
    let contract = "type = protected\nprotected_modules = app.web\nas_packages = False\n\
                    allowed_importers =\n    app.domain.**\n    app.domain.*\n";
    let p = project("other_tools_wild_importers", &files);
    p.write(".importlinter", &linter("", contract));
    let exclude = json!(["app.web.__init__", "app.domain.?*", a, deep]);
    assert_eq!(judged(&p).1["exclude"], exclude);

    let p = project("other_tools_wild_too_many", &files);
    for i in 0..101 {
        p.write(&format!("app/shared/m{i}.py"), "");
    }
    let contract = format!("{FORBIDDEN}ignored_imports = app.shared.* -> app.web\n");
    p.write(".importlinter", &linter("", &contract));
    let many = Left("`app.shared.* -> app.web` stands for 101 imports");
    assert_eq!(judged(&p).0, many);
}

/// The `exclude` and `unused-allowances` of the forbidden contract with the options `more`, in
/// a project with one import of `app.web.views` by `app.domain.a`, the text of its table, and
/// whether the import crosses it.
fn exceptions(name: &str, more: &str) -> (Value, Value, String, bool) {
    let one_import = ("app/domain/a.py", "from app.web.views import X\n");
    let p = project(&format!("other_tools_unused_{name}"), &[one_import]);
    p.write(".importlinter", &linter("", &format!("{FORBIDDEN}{more}")));
    let report = recommended(&p);
    let wall = converted(&report)[0];
    let entry = &wall["entry"];
    (
        entry["exclude"].clone(),
        entry["unused-allowances"].clone(),
        wall["toml"].as_str().unwrap().to_owned(),
        wall["crossings"] != json!([]),
    )
}

#[test]
fn an_ignored_import_has_to_be_there_as_the_file_asks() {
    let used = "ignored_imports = app.domain.a -> app.web.views\n";
    let pair = json!({ "importer": "app.domain.a.*", "imported": "app.web.views.*" });
    for (name, alerting, expected) in [
        ("unset", "", json!("error")),
        (
            "error",
            "unmatched_ignored_imports_alerting = error\n",
            json!("error"),
        ),
        (
            "warn",
            "unmatched_ignored_imports_alerting = warn\n",
            json!("warning"),
        ),
        (
            "none",
            "unmatched_ignore_imports_alerting = none\n",
            Value::Null,
        ),
        // The key would ask for the allowed import too, which need not be there.
        (
            "allowed",
            "allowed_imports = app.domain.b -> app.web.views\n",
            Value::Null,
        ),
    ] {
        let (exclude, unused, ..) = exceptions(name, &format!("{used}{alerting}"));
        assert_eq!((&exclude[0], &unused), (&pair, &expected), "{name}");
    }
    let two = "ignored_imports =\n    app.domain.a -> app.web.views\n    app.domain -> app.web\n    \
               app.shared -> app.web\n";
    let (_, unused, toml, _) = exceptions("idle", two);
    assert_eq!(unused, Value::Null);
    let note = "  # { importer = \"app.domain.__init__\", imported = \"app.web.__init__\" } accepts no \
                import now, so `unused-allowances` is not set\n";
    assert!(toml.contains(note), "{toml}");
}

/// To import-linter an ignored import matches nothing when one of its sides is no module, and
/// the contract judges the import it seems to name.
#[test]
fn an_ignored_import_of_no_module_accepts_nothing() {
    for (name, ignored) in [
        ("object", "app.domain.a -> app.web.views.X"),
        ("importer", "app.domain.b -> app.web.views"),
        ("segment", "app.gone.* -> app.web.views"),
        ("below", "app.gone.** -> app.web.views"),
    ] {
        let (exclude, unused, toml, crossed) =
            exceptions(name, &format!("ignored_imports = {ignored}\n"));
        assert_eq!((exclude, unused, crossed), (Value::Null, Value::Null, true));
        let note = format!(
            "name = \"c\"  # `{ignored}` names no module in the analyzed files, so it accepts no \
             import\n"
        );
        assert!(toml.contains(&note), "{toml}");
    }
    let one_there = "ignored_imports =\n    app.domain.a -> app.web.views\n    \
                     app.domain.a -> app.web.gone\n";
    let (exclude, unused, toml, crossed) = exceptions("one_there", one_there);
    let pair = json!([{ "importer": "app.domain.a.*", "imported": "app.web.views.*" }]);
    assert_eq!((exclude, unused, crossed), (pair, json!("error"), false));
    assert!(
        toml.contains("# `app.domain.a -> app.web.gone` names no module"),
        "{toml}"
    );
}

#[test]
fn protected_modules_are_imported_by_the_allowed_ones() {
    let two = "type = protected\nprotected_modules =\n    app.web\n    app.shared\n\
               allowed_importers = app.domain\n";
    let between = [("app/shared/u.py", "import app.web.views\n")];
    let inside = [("app/web/b.py", "import app.web.views\n"), ONE_IMPORT];
    check_all(
        "protected",
        &[
            (
                "direct",
                &[ONE_IMPORT, between[0]],
                "",
                PROTECTED,
                BROKEN,
                Crossed,
            ),
            ("chain", &CHAIN, "", PROTECTED, KEPT, Holds),
            (
                "tests_outside_root",
                &[
                    ("tests/__init__.py", ""),
                    ("tests/test_a.py", "import app.web.views\n"),
                ],
                "",
                PROTECTED,
                KEPT,
                Holds,
            ),
            (
                "from_package",
                &[("app/domain/a.py", "from app import web\n")],
                "",
                PROTECTED,
                BROKEN,
                Crossed,
            ),
            ("two_apart", &between, "", two, BROKEN, Crossed),
            ("two_inside", &inside, "", two, KEPT, Holds),
            (
                "nested",
                &[],
                "",
                "type = protected\nprotected_modules =\n    app.web\n    app.web.views\n\
                 allowed_importers = app.domain\n",
                KEPT,
                Left("`app.web.views` is inside `app.web`"),
            ),
        ],
    );
    let files = [CHAIN[0], CHAIN[1], ("app/domain/b.py", "")];
    let p = project("other_tools_protected_table", &files);
    let ignored = format!("{PROTECTED}ignored_imports = app.domain.b -> app.web\n");
    p.write(".importlinter", &linter("", &ignored));
    assert_eq!(
        judged(&p).1,
        json!({
            "name": "c",
            "importers": ["app.*"],
            "exclude": [
                "app.web.*",
                "app.shared.*",
                { "importer": "app.domain.b.*", "imported": "app.web.__init__" },
            ],
            "forbid-imports": ["app.web.*"],
            "type-checking": "report",
        })
    );
    // The package itself and the allowed one judge nothing.
    let report = recommended(&project_with(&p, "other_tools_protected_count", &CHAIN));
    assert_eq!(converted(&report)[0]["modules"], 3);
}

/// A project of `files` with the `.importlinter` of `p`.
fn project_with(p: &Project, name: &str, files: &[(&str, &str)]) -> Project {
    let other = project(name, files);
    other.write(".importlinter", &p.read(".importlinter"));
    other
}

#[test]
fn private_modules_are_a_group_of_forbidden_imports() {
    let private = "type = private_modules\n";
    let of_web = [
        ("app/domain/a.py", "import app.web._impl\n"),
        ("app/web/_impl.py", ""),
    ];
    let top = [
        ("app/_impl.py", ""),
        ("app/domain/a.py", "import app._impl\n"),
    ];
    check_all(
        "private",
        &[
            ("of_package", &of_web, "", private, BROKEN, Crossed),
            ("of_root", &top, "", private, KEPT, Holds),
            // `<private>` judges no test code.
            (
                "tests_inside",
                &[
                    ("app/web/_impl.py", ""),
                    ("app/tests/__init__.py", ""),
                    ("app/tests/test_a.py", "import app.web._impl\n"),
                ],
                "",
                private,
                BROKEN,
                Holds,
            ),
            // It takes the outermost private name, `app._p`, which `app` owns.
            (
                "nested",
                &[
                    ("app/_p/__init__.py", ""),
                    ("app/_p/_q.py", ""),
                    ("app/domain/a.py", "import app._p._q\n"),
                ],
                "",
                private,
                BROKEN,
                Holds,
            ),
            (
                "of_one_package",
                &of_web,
                "",
                "type = private_modules\npackages_with_private_modules = app.web\n",
                BROKEN,
                Left("heki has no key for `packages_with_private_modules`"),
            ),
        ],
    );
}

#[test]
fn a_contract_heki_does_not_convert_is_named_with_the_reason() {
    check_all(
        "left",
        &[
            (
                "cycles",
                &[],
                "",
                "type = acyclic_siblings\nancestors = app\n",
                KEPT,
                Left("acyclic_siblings; IMP101 reports import cycles"),
            ),
            // import-linter reads neither: the plugin is not there, and a type is required.
            (
                "plugin",
                &[],
                "",
                "type = in_house\n",
                BROKEN,
                Left("in_house; heki does not know this contract type"),
            ),
            (
                "no_source",
                &[],
                "",
                "type = forbidden\nforbidden_modules = app.web\n",
                BROKEN,
                Left("it sets no `source_modules`"),
            ),
            (
                "no_importers",
                &[],
                "",
                "type = protected\nprotected_modules = app.web\n",
                BROKEN,
                Left("it sets no `allowed_importers`"),
            ),
            // The session gives a name of import-linter another meaning.
            (
                "own_type",
                &[],
                "contract_types =\n    layers: app.own.Layers\n    forbidden : app.own.Contract\n",
                FORBIDDEN,
                BROKEN,
                Left("forbidden; the project defines this type itself"),
            ),
            (
                "colon",
                &[],
                "",
                &FORBIDDEN.replace("app.web", "app.web:views"),
                BROKEN,
                Left("`app.web:views` names no module"),
            ),
            (
                "bracket",
                &[],
                "",
                &FORBIDDEN.replace("app.web", "[app.web"),
                BROKEN,
                Left("`[app.web` names no module"),
            ),
        ],
    );
}

/// A contract that no import crosses, and that would make `heki check` fail or say nothing.
#[test]
fn what_the_trial_refuses_is_not_converted() {
    let alone = format!("{FORBIDDEN}as_packages = False\n");
    let init = |text| ("app/__init__.py", text);
    let own = ("app/domain/a.py", "import app\n");
    check_all(
        "refused",
        &[
            // `app/domain/__init__.py` holds no code, so nothing is judged there.
            (
                "empty_package",
                &[("app/domain/a.py", "")],
                "",
                &alone,
                KEPT,
                Left(
                    "`importers` entry `app.domain.__init__` of import-boundaries `c` names only \
                     the package `app.domain`, whose `__init__.py` holds no code: `app.domain.*` \
                     names the package and the modules below it",
                ),
            ),
            // `heki check` does not follow `import app` in a module of `app`.
            (
                "own_package",
                &[own, init("import app.web.views\n")],
                "",
                FORBIDDEN,
                BROKEN,
                Left(
                    "an import of a package by the code inside it leads to `app.web.views`, and \
                     heki does not follow such an import",
                ),
            ),
            (
                "own_package_from_outside",
                &[
                    ("app/domain/a.py", "import app.shared.u\n"),
                    ("app/shared/u.py", "import app\n"),
                    init("import app.web.views\n"),
                ],
                "",
                FORBIDDEN,
                BROKEN,
                Left(
                    "an import of a package by the code inside it leads to `app.web.views`, and \
                     heki does not follow such an import",
                ),
            ),
            (
                "own_package_harmless",
                &[own, init("import app.shared\n")],
                "",
                FORBIDDEN,
                KEPT,
                Holds,
            ),
            (
                "own_package_loaded_only",
                &[
                    ("app/domain/a.py", "import app.shared\n"),
                    init("import app.web.views\n"),
                ],
                "",
                FORBIDDEN,
                KEPT,
                Holds,
            ),
            (
                "own_package_and_chain",
                &[
                    ("app/domain/a.py", "import app, app.web\n"),
                    init("import app.web.views\n"),
                ],
                "",
                FORBIDDEN,
                BROKEN,
                Crossed,
            ),
        ],
    );
    // The entries of the other keys, which may be meant, fail only when the configuration says so.
    let p = project("other_tools_refused_strict", &[]);
    let of_gone = FORBIDDEN.replace("app.web", "app.gone");
    p.write(".importlinter", &linter("", &of_gone));
    for (config, left) in [
        ("", 0),
        ("[lint]\nunmatched-contract-entries = \"error\"\n", 1),
    ] {
        p.write("heki.toml", config);
        let tool = &recommended(&p)["other_tool"];
        assert_eq!(
            tool["not_converted"].as_array().unwrap().len(),
            left,
            "{tool}"
        );
    }
}

/// Of several contracts, only those over the importer that imports its own package are left out.
#[test]
fn a_contract_is_left_out_for_its_own_importers() {
    let p = project(
        "other_tools_own_importers",
        &[
            ("app/__init__.py", "import app.web.views\n"),
            ("app/domain/a.py", "import app\n"),
            ("app/shared/u.py", ""),
        ],
    );
    let of_shared = FORBIDDEN.replace("app.domain", "app.shared");
    let ini = linter("", FORBIDDEN);
    p.write(
        ".importlinter",
        &format!("{ini}[importlinter:contract:d]\nname = d\n{of_shared}"),
    );
    let report = recommended(&p);
    let names = |of: &[&Value]| of.iter().map(|w| w["name"].clone()).collect::<Vec<_>>();
    let entries: Vec<&Value> = converted(&report).iter().map(|w| &w["entry"]).collect();
    assert_eq!(names(&entries), ["d"]);
    let left = report["other_tool"]["not_converted"].as_array().unwrap();
    assert_eq!(names(&left.iter().collect::<Vec<_>>()), ["c"]);
}

/// A contract whose reports `per-file-ignores` hides is not one the configuration keeps, also in
/// the test code import-linter judges.
#[test]
fn a_contract_whose_reports_are_hidden_is_not_converted() {
    let p = project(
        "other_tools_hidden",
        &[
            ("app/tests/__init__.py", ""),
            ("app/tests/test_a.py", "X = 1\n"),
        ],
    );
    let of_app = "[importlinter:contract:d]\nname = d\ntype = protected\n\
                  protected_modules = app.web\nallowed_importers = app.shared\n";
    p.write(
        ".importlinter",
        &format!("{}{of_app}", linter("", FORBIDDEN)),
    );
    p.write(
        "heki.toml",
        "[lint.per-file-ignores]\n\"app/tests/**\" = [\"IMP\"]\n",
    );
    let report = recommended(&p);
    assert_eq!(converted(&report).len(), 1);
    assert_eq!(
        report["other_tool"]["not_converted"],
        json!([{
            "name": "d",
            "why": "`per-file-ignores` hides IMP201 in app/tests/__init__.py",
        }])
    );
}

/// A module's own status decides its pattern: a package that holds no module yet gets the pattern
/// of its `__init__.py`, not one that takes the modules a change adds below it.
#[test]
fn a_package_without_a_module_is_a_package() {
    let imports = ("app/domain/__init__.py", "import app.web.views\n");
    let p = project("other_tools_childless", &[imports]);
    let alone = format!("{FORBIDDEN}as_packages = False\n").replace("app.web", "app.web.views");
    p.write(".importlinter", &linter("", &alone));
    let (found, entry) = judged(&p);
    assert_eq!(
        (found, &entry["importers"]),
        (Crossed, &json!(["app.domain.__init__"]))
    );
    let ignored = format!("{FORBIDDEN}ignored_imports = app.domain -> app.web.views\n");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(".importlinter", &linter("", &ignored));
    let (found, entry) = judged(&p);
    let pair = json!({ "importer": "app.domain.__init__", "imported": "app.web.views.*" });
    assert_eq!((found, &entry["exclude"][0]), (Holds, &pair));
    p.write("app/domain/a.py", "import app.web.views\n");
    assert_eq!(p.check(&["--select", "IMP201"]).0, 1);
}

/// A contract the configuration declares already is proposed no more only when the declared one
/// is as strict.
#[test]
fn a_weaker_contract_of_the_configuration_is_not_the_converted_one() {
    let in_function = "def f():\n    import app.web.views\n";
    let p = project("other_tools_declared", &[("app/domain/a.py", in_function)]);
    let table = "[[import-boundaries]]\nname = \"own\"\nimporters = [\"app.domain.*\"]\n\
                 forbid-imports = [\"app.web.*\"]\n";
    let covers = |declared: &str| {
        p.write("heki.toml", declared);
        let report = recommended(&p);
        let declared = report["import_walls"]["declared"].as_u64().unwrap();
        assert_eq!(
            declared as usize + converted(&report).len(),
            1,
            "{report:#}"
        );
        declared == 1
    };
    // An import inside a function is none of those that loading a module loads.
    let direct = format!("{FORBIDDEN}allow_indirect_imports = True\n");
    p.write(".importlinter", &linter("", &direct));
    for (reach, covered) in [
        ("", true),
        ("reach = \"statement\"\n", true),
        ("reach = \"all\"\n", true),
        ("reach = \"import-time\"\n", false),
    ] {
        let declared = format!("{table}type-checking = \"report\"\n{reach}");
        assert_eq!(covers(&declared), covered, "{declared}");
    }
    p.write(".importlinter", &linter("", FORBIDDEN));
    let (reach, checking) = ("reach = \"all\"\n", "type-checking = \"report\"\n");
    let same = format!("{table}{reach}{checking}");
    for (declared, covered) in [
        (same.clone(), true),
        (
            same.replace("[\"app.web.*\"]", "[\"app.web.*\", \"app.shared.*\"]"),
            true,
        ),
        (format!("{same}message = \"Ask.\"\n"), true),
        (format!("{same}rationale = \"Layers.\"\n"), true),
        (format!("{same}owner = \"web\"\n"), true),
        (format!("{same}test-message = \"Use the fake.\"\n"), true),
        (format!("{table}{checking}"), false),
        (format!("{table}{reach}"), false),
        (format!("{same}fail = true\n"), true),
        (format!("{same}fail = false\n"), false),
        (format!("{same}exclude = [\"app.domain.a.*\"]\n"), false),
        (
            format!("{same}allow-imports = [\"app.web.views\"]\n"),
            false,
        ),
        (same.replace("app.web.*", "app.web.views"), false),
    ] {
        assert_eq!(covers(&declared), covered, "{declared}");
    }
}

/// The names of a contract are those under the source root the block sets, so its table is
/// written with it, whichever key holds them.
#[test]
fn a_contract_keeps_the_source_root_it_was_tried_with() {
    let external = "type = forbidden\nsource_modules = app.domain\nforbidden_modules = sqlite3\n";
    let alone = format!("{external}as_packages = False\n");
    let ignored = format!("{alone}ignored_imports = app.shared.u -> sqlite3\n");
    let direct = format!("{alone}allow_indirect_imports = True\n");
    for (name, contract) in [
        ("packages", external),
        ("alone", &alone),
        ("ignored", &ignored),
        ("direct", &direct),
        ("protected", PROTECTED),
    ] {
        let p = Project::new(&format!("other_tools_source_root_{name}"));
        for (path, text) in PLAIN {
            p.write(&format!("backend/{path}"), text);
        }
        p.write("backend/app/domain/__init__.py", "import app.shared.v\n");
        p.write("backend/app/domain/a.py", "");
        p.write("backend/app/main.py", "import app.domain, app.shared.u\n");
        p.write("backend/app/shared/v.py", "");
        let u = match name {
            "ignored" => "import sqlite3\n",
            _ => "",
        };
        p.write("backend/app/shared/u.py", u);
        if name == "ignored" {
            p.write("backend/app/shared/v.py", "import app.shared.u\n");
        }
        p.write(
            ".importlinter",
            &linter("include_external_packages = True\n", contract),
        );
        let report = recommended(&p);
        assert_eq!(converted(&report)[0]["crossings"], json!([]), "{name}");
        let config = report["config_toml"].as_str().unwrap();
        assert!(config.contains("src = [\"backend\"]"), "{name}: {config}");
    }
}

/// The text of the table reaches a TOML file and a shell as it is.
#[test]
fn the_table_of_a_contract_keeps_its_words() {
    let toml = toml_contract("tool.importlinter", "root_package = \"app\"").replace(
        "\"Ask first.\"",
        "\"\"\"\nAsk \"first\":\n\n[[tool.importlinter.contracts]]\nabove.\n\"\"\"\n\
         ignored_imports = [\"app.domain.a -> app.web.views\"]",
    );
    let p = project("other_tools_words_guidance", &[ONE_IMPORT]);
    p.write("importlinter.toml", &toml);
    let report = recommended(&p);
    assert_eq!(
        converted(&report)[0]["entry"]["message"],
        "Ask \"first\": [[tool.importlinter.contracts]] above."
    );
    for (name, option) in [
        ("$HOME kept", "--record-contract '$HOME kept'"),
        ("--domain", "--record-contract=--domain"),
    ] {
        let p = project("other_tools_words_name", &[ONE_IMPORT]);
        let ini = linter("", FORBIDDEN).replace("name = c", &format!("name = {name}"));
        p.write(".importlinter", &ini);
        let (_, all, _) = p.heki(&["recommend", "--all"]);
        let record = format!("`heki check --update-baseline {option}`.\n");
        assert!(all.contains(&record), "{all}");
    }
}

#[test]
fn a_name_with_two_meanings_is_not_converted() {
    let p = project("other_tools_two_meanings", &[ONE_IMPORT]);
    p.write("app/__init__.py", "class web:\n    pass\n");
    let ignored = format!("{FORBIDDEN}ignored_imports = app.domain.a -> app.web\n");
    p.write(".importlinter", &linter("", &ignored));
    let report = recommended(&p);
    assert!(converted(&report).is_empty(), "{report:#}");
    let left = &report["other_tool"]["not_converted"][0];
    assert_eq!(left["name"], "c");
    assert!(left["why"].as_str().unwrap().contains("app.web"), "{left}");
}

#[test]
fn a_module_that_is_gone() {
    // A forbidden module that is gone guards nothing: `heki check` warns about the entry.
    let p = project("other_tools_missing_forbidden", &[]);
    let contract = "type = forbidden\nsource_modules = app.domain\nforbidden_modules = app.gone\n";
    p.write(".importlinter", &linter("", contract));
    assert_eq!(judged(&p).0, Holds);
    let (_, _, err) = p.check(&["--select", "IMP201"]);
    assert!(
        err.contains("warning: `forbid-imports` entry `app.gone.*`"),
        "{err}"
    );
    // Importers that name nothing would stop `heki check`.
    let p = project("other_tools_missing_root", &[]);
    let ini = linter("", PROTECTED).replace("root_package = app", "root_packages =\n    lib");
    p.write(".importlinter", &ini);
    let why = "`importers` entry `lib.*` of import-boundaries `c` names no module in the analyzed \
               files";
    assert_eq!(judged(&p).0, Left(why));
}

/// One forbidden contract that holds, in the words of a TOML file, below `prefix`.
fn toml_contract(prefix: &str, root: &str) -> String {
    let table = |rest: &str| match (prefix, rest) {
        ("", rest) => rest.to_owned(),
        (prefix, "") => prefix.to_owned(),
        (prefix, rest) => format!("{prefix}.{rest}"),
    };
    let header = match table("") {
        none if none.is_empty() => String::new(),
        table => format!("[{table}]\n"),
    };
    format!(
        "{header}{root}\n[[{}]]\nname = \"c\"\ntype = \"forbidden\"\n\
         source_modules = [\"app.domain\"]\nforbidden_modules = [\"app.web\", \"\"]\n\
         as_packages = true\nbroken_contract_guidance = \"Ask first.\"\n",
        table("contracts")
    )
}

#[test]
fn the_first_file_with_a_configuration_is_read() {
    let ini = linter(
        "",
        &format!("{FORBIDDEN}broken_contract_guidance =\n    Ask\n    first.\n"),
    );
    let of_tool = toml_contract("tool.importlinter", "root_package = \"app\"");
    let entry = json!({
        "name": "c",
        "importers": ["app.domain.*"],
        "forbid-imports": ["app.web.*"],
        "type-checking": "report",
        "reach": "all",
        "message": "Ask first.",
    });
    for (file, text) in [
        ("setup.cfg", ini.as_str()),
        (".importlinter", ini.as_str()),
        ("pyproject.toml", of_tool.as_str()),
        ("importlinter.toml", of_tool.as_str()),
        (
            "importlinter.toml",
            &toml_contract("", "root_packages = [\"app\"]"),
        ),
    ] {
        let p = project("other_tools_files", &[]);
        p.write("setup.cfg", "[metadata]\nname = app\n");
        p.write("pyproject.toml", "[project]\nname = \"app\"\n");
        p.write(file, text);
        let report = recommended(&p);
        assert_eq!(report["other_tool"]["file"], file);
        assert_eq!(converted(&report)[0]["entry"], entry, "{file}");
    }
    let p = project("other_tools_order", &[]);
    p.write("importlinter.toml", &of_tool);
    p.write(".importlinter", &ini);
    assert_eq!(recommended(&p)["other_tool"]["file"], ".importlinter");
    // Tables that are not the tool's, and a tool without contracts.
    let p = project("other_tools_none", &[]);
    p.write("importlinter.toml", "title = \"notes\"\n");
    p.write("setup.cfg", "# importlinter\n[metadata]\nname = app\n");
    assert_eq!(recommended(&p)["other_tool"], Value::Null);
    p.write("importlinter.toml", "root_package = \"app\"\n");
    assert_eq!(recommended(&p)["other_tool"]["contracts"], 0);
    // A table without a key is no configuration, and the next file is read.
    let empty = "[project]\nname = \"app\"\n[tool.importlinter]\n";
    p.write("pyproject.toml", empty)
        .write("importlinter.toml", &of_tool);
    let report = recommended(&p);
    assert_eq!(report["other_tool"]["file"], "importlinter.toml");
}

/// import-linter reads an ini file with Python's `configparser`, which fills a value in from the
/// other keys of its section and from `[DEFAULT]`.
#[test]
fn the_options_are_those_configparser_gives() {
    let p = project("other_tools_configparser", &[ONE_IMPORT]);
    let ini = "\
[DEFAULT]
base = app
who = somebody
allow_indirect_imports = True
broken_contract_guidance = 100%% of
  %(Who)s
[flake8]
format = %(path)s
[importlinter]
root_package = web
root_packages =
    %(base)s
[importlinter:contract:c]
name = c
who = the team
type = protected
protected_modules = %(base)s.web
allowed_importers =
";
    p.write("setup.cfg", ini);
    let left = |p: &Project| recommended(p)["other_tool"]["not_converted"][0]["why"].clone();
    assert_eq!(left(&p), "heki has no key for `allow_indirect_imports`");
    let ini = ini
        .replace("allow_indirect_imports = True\n", "")
        .replace("base = app\nwho = somebody\n", "name = another\n")
        .replace("%(base)s", "app")
        .replace("%(Who)s", "%(name)s")
        .replace("who = the team\n", "");
    p.write("setup.cfg", &ini);
    assert_eq!(
        judged(&p),
        (
            Crossed,
            json!({
                "name": "c",
                "importers": ["app.*"],
                "exclude": ["app.web.*"],
                "forbid-imports": ["app.web.*"],
                "type-checking": "report",
                "message": "100% of c",
            })
        )
    );
}

#[test]
fn a_file_the_tool_cannot_read_is_a_warning() {
    for (file, text, says) in [
        (
            ".importlinter",
            "[importlinter]\nroot_package = app\nroot_package = web\n",
            ".importlinter:3: the key `root_package` is there twice",
        ),
        (
            ".importlinter",
            "[importlinter]\ninclude_external_packages = True\n",
            ".importlinter: it sets no `root_package` or `root_packages`",
        ),
        (
            "importlinter.toml",
            "root_package = \"app\"\ncontracts = [\n",
            "importlinter.toml:2: ",
        ),
        (
            "importlinter.toml",
            "root_package = \"app\"\ncontracts = [1]\n",
            "importlinter.toml: `contracts` is no array of tables",
        ),
        (
            "importlinter.toml",
            "root_package = \"app\"\ncontracts = \"none\"\n",
            "importlinter.toml: `contracts` is no array of tables",
        ),
        (
            ".importlinter",
            "[importlinter]\nroot_package = 50%\n",
            ".importlinter: in [importlinter], a `%` in the value of `root_package` names no key",
        ),
        (
            ".importlinter",
            "[importlinter]\nroot_package = app\n[importlinter:contract:c]\nname = %(name)s\n",
            ".importlinter: in [importlinter:contract:c], a `%` in the value of `name` names no key",
        ),
    ] {
        let p = project("other_tools_unreadable", &[ONE_IMPORT]);
        p.write(file, text);
        for command in [&["recommend"][..], &["init", "--yes"]] {
            let (code, out, err) = p.heki(command);
            assert_eq!(code, 0, "{out}{err}");
            let line = err.lines().find(|l| l.starts_with("warning: ")).unwrap();
            assert!(line.starts_with(&format!("warning: {says}")), "{line}");
            let end = ", so heki converts no contract of import-linter";
            assert!(line.ends_with(end), "{line}");
        }
        assert_eq!(p.read(file), text);
        assert!(!p.read("heki.toml").contains("import-boundaries"));
    }
    let p = project("other_tools_not_utf8", &[]);
    std::fs::write(p.dir.join(".importlinter"), b"[importlinter]\n# \xff\n").unwrap();
    let (_, _, err) = p.heki(&["recommend"]);
    assert!(err.starts_with("warning: .importlinter: "), "{err}");
}

#[test]
fn a_file_below_the_root_is_only_named() {
    let p = Project::new("other_tools_below");
    let ini = linter("", FORBIDDEN);
    for dir in ["api", "tests/data/sample"] {
        for (path, text) in PLAIN {
            p.write(&format!("{dir}/src/{path}"), text);
        }
        p.write(&format!("{dir}/.importlinter"), &ini);
    }
    let named = "note: api/.importlinter holds contracts of import-linter: to convert them, run \
                 `heki recommend --all` in api/, which needs a heki configuration of its own (an \
                 empty heki.toml will do)\n";
    let (_, _, err) = p.heki(&["recommend"]);
    assert_eq!(err.matches("holds contracts of").count(), 1, "{err}");
    assert!(err.contains(named), "{err}");
    assert_eq!(recommended(&p)["other_tool"], Value::Null);
    let (_, _, err) = p.heki(&["init", "--yes"]);
    assert!(err.contains(named), "{err}");
    // As it says.
    p.write("api/heki.toml", "");
    let api = Project {
        dir: p.dir.join("api"),
    };
    let (_, all, err) = api.heki(&["recommend", "--all"]);
    assert!(all.contains("\n  `c` of .importlinter\n"), "{all}{err}");
    let report = recommended(&api);
    let config = report["config_toml"].as_str().unwrap();
    assert!(
        config.contains("importers = [\"app.domain.*\"]"),
        "{config}"
    );
    api.write("heki.toml", config);
    assert_eq!(api.check(&[]).0, 0);
}

/// Five contracts that hold, one that four files cross, and one heki does not convert.
fn many() -> Project {
    let mut ini = "[importlinter]\nroot_package = app\n".to_owned();
    let mut add = |id: usize, name: &str, rest: &str| {
        ini.push_str(&format!(
            "\n[importlinter:contract:{id}]\nname = {name}\n{rest}"
        ));
    };
    for i in 0..5 {
        let rest =
            format!("type = forbidden\nsource_modules = app.m{i}\nforbidden_modules = app.web\n");
        add(i, "quiet", &rest);
    }
    add(5, "domain", FORBIDDEN);
    add(6, "no cycles", "type = acyclic_siblings\nancestors = app\n");
    add(7, "private", "type = private_modules\n");
    let p = project("other_tools_many", &[]);
    for i in 0..5 {
        p.write(&format!("app/m{i}.py"), "");
    }
    for i in 0..4 {
        let twice = "import app.web, app.web.views\n";
        p.write(
            &format!("app/domain/a{i}.py"),
            if i == 3 {
                twice
            } else {
                "import app.web.views\n"
            },
        );
    }
    p.write(".importlinter", &ini);
    p
}

#[test]
fn init_writes_every_converted_contract() {
    let p = many();
    let before = p.read(".importlinter");
    let (code, out, err) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{out}{err}");
    for line in [
        "heki.toml holds 7 of the 8 contract(s) of .importlinter: 6 enabled, 1 commented out \
         because imports cross them now, such as app/domain/a0.py:1, which leads to app.web.",
        "heki also follows the `__init__.py` of each package an import loads, which import-linter \
         does not. Keep `lint-imports` in CI until you have decided on those.",
        "`<private>` judges no test code, and takes the outermost private name of a module \
         (`app._a` of `app._a._b`), unlike the contract of import-linter it comes from.",
        "Not converted: `no cycles` (acyclic_siblings; IMP101 reports import cycles).",
    ] {
        assert!(err.lines().any(|l| l == line), "{line}\n{err}");
    }
    assert!(!err.contains("but for 4 import(s)"), "{err}");
    let config = p.read("heki.toml");
    let enabled = |line: &str| config.lines().filter(|l| *l == line).count();
    assert_eq!(enabled("[[import-boundaries]]"), 6, "{config}");
    // Contracts of one name get a number each.
    assert_eq!(
        enabled("name = \"quiet\"") + enabled("name = \"quiet (5)\""),
        2
    );
    let crossed = "\
# `domain` of .importlinter, but for 4 import(s):
#   app/domain/a0.py:1, which leads to app.web
#   app/domain/a1.py:1, which leads to app.web
#   app/domain/a2.py:1, which leads to app.web
#   and 1 more
# To keep it from now on, enable it and record these: `heki check --update-baseline --record-contract domain`.
# Without a baseline, `heki check --baseline heki-baseline.toml --update-baseline` records a first one.
# [[import-boundaries]]
# name = \"domain\"
";
    assert!(config.contains(crossed), "{config}");
    assert_eq!(p.read(".importlinter"), before);
    assert_eq!(p.check(&[]).0, 0);

    // The table enabled, and its crossings recorded as the comment says: in a first baseline,
    // then those of another contract in the one there is.
    let (above, table) = config.split_once("# Without a baseline").unwrap();
    let (table, below) = table.split_once("\n\n").unwrap();
    let table = table.replace("\n# ", "\n");
    p.write("heki.toml", &format!("{above}#{table}\n\n{below}"));
    assert_eq!(p.check(&[]).0, 1);
    let file = ["--baseline", "heki-baseline.toml"];
    let recorded = p.check(&[&file[..], &["--update-baseline"]].concat());
    assert_eq!(recorded.0, 0, "{recorded:?}");
    assert_eq!(p.check(&file).0, 0);
    p.write("app/m1.py", "import app.web\n");
    assert_eq!(p.check(&file).0, 1);
    let update = ["--update-baseline", "--record-contract", "quiet (2)"];
    let recorded = p.check(&[&file[..], &update].concat());
    assert_eq!(recorded.0, 0, "{recorded:?}");
    assert_eq!(p.check(&file).0, 0);
    // What the configuration has is not proposed again.
    let report = recommended(&p);
    assert!(converted(&report).is_empty(), "{report:#}");
    assert_eq!(report["import_walls"]["declared"], 7);
}

/// The comment above a table names the import each chain ends with, and says why import-linter may
/// not report one through the `__init__.py` of a package.
#[test]
fn a_crossed_contract_says_how_its_chain_runs() {
    let says = "# `import a.b` runs `a/__init__.py` too, so heki follows the imports of that file. \
                import-linter counts them only for an import of `a` itself.\n";
    let by_package = [
        ("app/domain/a.py", "import app.models.base\n"),
        ("app/models/__init__.py", "\nfrom app.web.views import X\n"),
        ("app/models/base.py", ""),
    ];
    for (name, files, through, by_a_package) in [
        ("package", &by_package[..], "app/models/__init__.py:2", true),
        ("module", &CHAIN[..], "app/shared/u.py:1", false),
    ] {
        let p = project(&format!("other_tools_through_{name}"), files);
        p.write(".importlinter", &linter("", FORBIDDEN));
        let report = recommended(&p);
        assert_eq!(converted(&report)[0]["crossings"][0]["through"], through);
        let (code, out, err) = p.heki(&["init", "--yes"]);
        assert_eq!(code, 0, "{out}{err}");
        let config = p.read("heki.toml");
        let line = format!("#   app/domain/a.py:1, which leads to app.web through {through}\n");
        assert!(config.contains(&line), "{config}");
        assert_eq!(config.contains(says), by_a_package, "{config}");
    }
}

/// Contracts that report one import share the report, whose chain may end with an import that one
/// of them ignores.
#[test]
fn an_import_crossing_several_contracts_is_named_without_its_chain() {
    let files = [
        ("app/domain/a.py", "import app.shared.both\n"),
        ("app/shared/both.py", "import app.shared.u, app.shared.v\n"),
        ("app/shared/u.py", "import app.web.views\n"),
        ("app/shared/v.py", "import app.web.views\n"),
    ];
    let p = project("other_tools_two_chains", &files);
    let but = |last: &str| format!("{FORBIDDEN}ignored_imports = {last} -> app.web.views\n");
    let (first, second) = (but("app.shared.u"), but("app.shared.v"));
    let ini = linter("", &first);
    p.write(
        ".importlinter",
        &format!("{ini}[importlinter:contract:d]\nname = d\n{second}"),
    );
    let report = recommended(&p);
    let crossings: Vec<&Value> = (converted(&report).iter())
        .map(|wall| &wall["crossings"])
        .collect();
    let shared = json!([{ "path": "app/domain/a.py", "line": 1, "imported": "app.web" }]);
    assert_eq!(crossings, [&shared, &shared]);
    p.write(".importlinter", &ini);
    let report = recommended(&p);
    let alone = &converted(&report)[0]["crossings"][0];
    assert_eq!(alone["through"], "app/shared/v.py:1");
}

#[test]
fn without_a_choice_the_converted_contracts_are_commented_out() {
    let p = many();
    let (code, out, err) = p.heki(&["init", "--yes"]);
    assert_eq!(code, 0, "{out}{err}");
    let line = "heki.toml holds 7 of the 8 contract(s) of .importlinter: all commented out. \
                Imports cross 1 of them now, such as app/domain/a0.py:1, which leads to app.web.";
    assert!(err.lines().any(|l| l == line), "{err}");
    let config = p.read("heki.toml");
    let commented = config.lines().filter(|l| *l == "# [[import-boundaries]]");
    assert_eq!(commented.count(), 7, "{config}");

    let p = project("other_tools_quiet", &[]);
    p.write(".importlinter", &linter("", FORBIDDEN));
    let (_, _, err) = p.heki(&["init", "--yes"]);
    let line = "heki.toml holds 1 of the 1 contract(s) of .importlinter: all commented out.";
    assert!(err.lines().any(|l| l == line), "{err}");

    // Without a converted contract, only what stays with the tool is said.
    let p = project("other_tools_none_converted", &[]);
    let cycles = "type = acyclic_siblings\nancestors = app\n";
    p.write(".importlinter", &linter("", cycles));
    let (_, _, err) = p.heki(&["init", "--yes"]);
    let line = "Not converted: `c` (acyclic_siblings; IMP101 reports import cycles).";
    assert!(err.lines().any(|l| l == line), "{err}");
    assert!(!err.contains("contract(s) of .importlinter"), "{err}");
}

#[test]
fn recommend_counts_them_on_the_screen_and_prints_them_with_all() {
    let p = many();
    let (_, screen, _) = p.heki(&["recommend"]);
    let line = "  8 contract(s) of .importlinter (import-linter): 6 hold, imports cross 1, 1 not \
                converted. heki recommend --all prints them as import-boundaries\n";
    assert!(screen.contains(line), "{screen}");
    assert!(!screen.contains("quiet"), "{screen}");
    let (_, all, _) = p.heki(&["recommend", "--all"]);
    for text in [
        "  8 contract(s) of .importlinter\n  Not converted: `no cycles` (acyclic_siblings; IMP101 \
         reports import cycles).\n",
        "  `quiet` of .importlinter\n    judges 1 module(s)\n",
        "  `domain` of .importlinter\n    judges 5 module(s)\n      app/domain/a0.py:1, which \
         leads to app.web\n",
        "      and 1 more\n",
        "  name = \"quiet (5)\"\n",
    ] {
        assert!(all.contains(text), "{text}\n{all}");
    }
    let report = recommended(&p);
    let crossed = (converted(&report).into_iter())
        .find(|w| w["keeps"] == "`domain` of .importlinter")
        .unwrap();
    assert_eq!(crossed["crossings"].as_array().unwrap().len(), 3);
    assert_eq!(crossed["more_crossings"], 1);
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"own\"\nimporters = [\"app.m0.*\"]\n\
         forbid-imports = [\"app.web.*\"]\ntype-checking = \"report\"\nreach = \"all\"\n",
    );
    let (_, screen, _) = p.heki(&["recommend"]);
    let line = "5 hold, imports cross 1, 1 not converted, 1 declared already. heki";
    assert!(screen.contains(line), "{screen}");
}

#[test]
fn walls_of_the_structure_fill_the_places_the_contracts_leave() {
    let walls = |contracts: usize, more: &str| {
        let p = project(
            &format!("other_tools_places_{contracts}_{}", more.len()),
            &[],
        );
        for i in 0..6 {
            p.write(&format!("app/n{i}.py"), "import app.shared\n");
        }
        p.write("tests/__init__.py", "");
        for i in 0..4 {
            p.write(&format!("tests/test_{i}.py"), "import app.n0\n");
        }
        let mut ini =
            "[importlinter]\nroot_package = app\ninclude_external_packages = True\n".to_owned();
        for i in 0..contracts {
            ini.push_str(&format!(
                "[importlinter:contract:{i}]\nname = c{i}\ntype = forbidden\n\
                 source_modules = app.n{i}\nforbidden_modules = app.web\n"
            ));
        }
        ini.push_str(more);
        p.write(".importlinter", &ini);
        let report = recommended(&p);
        let walls = report["import_walls"]["walls"].as_array().unwrap();
        (walls.iter())
            .map(|w| w["form"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(walls(2, ""), ["converted", "converted", "tests"]);
    assert_eq!(walls(4, ""), ["converted"; 4]);
    // The wall a contract declares already is not proposed again, but for a contract that imports
    // cross: the wall holds.
    let of_tests = "[importlinter:contract:tests]\nname = tests\ntype = forbidden\n\
                    source_modules = app\nforbidden_modules = tests\n";
    assert_eq!(walls(1, of_tests), ["converted", "converted"]);
    let crossed = format!("{of_tests}    app.shared\n");
    assert_eq!(walls(1, &crossed), ["converted", "converted", "tests"]);
}

/// A project that declares contracts in import-linter, shares a state field, and has a directory
/// that is a source root: `heki init` enables what holds of each, and `heki check` has nothing to
/// say. The state field comes only with fewer than three walls, converted contracts among them.
#[test]
fn contracts_shared_state_and_a_source_root_are_enabled_together() {
    const STATE: [(&str, &str); 4] = [
        (
            "app/job.py",
            "class Job:\n    def __init__(self) -> None:\n        self.state = \"\"\n",
        ),
        (
            "app/runner.py",
            "from app.job import Job\n\n\ndef on(job: Job) -> None:\n    job.state = \"on\"\n\n\n\
             def off(job: Job) -> None:\n    job.state = \"off\"\n",
        ),
        (
            "app/show.py",
            "from app.job import Job\n\n\ndef show(job: Job) -> str:\n    return job.state\n",
        ),
        (
            "app/feed.py",
            "from app.job import Job\n\n\ndef feed(job: Job) -> str:\n    return job.state\n",
        ),
    ];
    // The program below the source root, and beside it.
    for (place, program) in [("below", "backend/"), ("beside", "")] {
        for contracts in 1..=3 {
            let p = Project::new(&format!("other_tools_state_{place}_{contracts}"));
            for (path, text) in PLAIN.iter().chain(&STATE) {
                p.write(&format!("{program}{path}"), text);
            }
            p.write("backend/helper.py", "X = 1\n")
                .write("backend/start.py", "import helper\n");
            let mut ini = "[importlinter]\nroot_package = app\n".to_owned();
            for (i, source) in ["job", "show", "feed"].iter().take(contracts).enumerate() {
                ini.push_str(&format!(
                    "[importlinter:contract:{i}]\nname = c{i}\ntype = forbidden\n\
                     source_modules = app.{source}\nforbidden_modules = app.web\n"
                ));
            }
            p.write(".importlinter", &ini);
            let (code, _, err) = p.heki(&["init", "--yes", "--contracts", "high"]);
            assert_eq!(code, 0, "{err}");
            let config = p.read("heki.toml");
            let enabled = |table: &str| config.matches(&format!("\n[[{table}]]\n")).count();
            assert_eq!(
                (enabled("import-boundaries"), enabled("write-owners")),
                (contracts, usize::from(contracts < 3)),
                "{place}: {config}"
            );
            assert!(
                config.contains("\nsrc = [\"backend\"]\n"),
                "{place}: {config}"
            );
            let (code, out, err) = p.heki(&["check"]);
            assert_eq!(code, 0, "{place}: {config}\n{out}{err}");
        }
    }
}
