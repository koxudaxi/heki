//! The modules of tach. Each small project has the imports beside it that tach 0.35.3 refuses
//! (`tach check --dependencies`, which exited with 1 when there are any).

use super::common::Project;
use super::{ONE_IMPORT, PLAIN, converted, linter, project, recommended};
use serde_json::{Value, json};

/// A small project: its name, its files beside [`PLAIN`], the settings of its `tach.toml`, its
/// modules, and each import tach refuses: `path:line`, and the module it is of.
type Small<'a> = (
    &'a str,
    &'a [(&'a str, &'a str)],
    &'a str,
    &'a str,
    &'a [&'a str],
);

/// `app.web` may import `app.domain`, and nothing else may import another module.
const LISTS: &str = r#"{ path = "app.domain", depends_on = [] }, { path = "app.web", depends_on = ["app.domain"] }, { path = "app.shared", depends_on = [] }"#;
const REFUSED: [&str; 1] = ["app/domain/a.py:1 app.web"];
const TWO_LAYERS: &str = r#"layers = ["top", "low"]"#;
const FOR_CHECKERS: &str = "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import app.web.views\nelse:\n    pass\n";

fn tach(settings: &str, modules: &str) -> String {
    format!("{settings}\nmodules = [{modules}]\n")
}

/// What `heki recommend` says of the `tach.toml` of the project, and the imports `heki check`
/// reports with the converted tables alone: `path:line`, and the module imported.
fn judged(p: &Project) -> (Value, Vec<String>) {
    let report = recommended(p);
    let mut config = String::new();
    if let Some(src) = report["config"].get("src") {
        config = format!("[tool.heki]\nsrc = {src}\n");
    }
    for wall in converted(&report) {
        config.push_str(wall["toml"].as_str().unwrap());
    }
    p.write("pyproject.toml", &config);
    let (_, out, err) = p.check(&["--select", "IMP201", "--output-format", "json"]);
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    let found: Value =
        serde_json::from_str(&out).unwrap_or_else(|_| panic!("{config}\n{out}{err}"));
    let place = |d: &Value| {
        let text = |key: &str| d[key].as_str().unwrap().replace('\\', "/");
        format!("{}:{} {}", text("path"), d["line"], text("target"))
    };
    let mut found: Vec<String> = found.as_array().unwrap().iter().map(place).collect();
    found.sort();
    (report["other_tool"].clone(), found)
}

/// Whether `reported` holds the imports `refused` and no other one.
fn are_same(reported: &[String], refused: &[&str]) -> bool {
    let is_same = |(found, tach): (&String, &&str)| {
        found
            .strip_prefix(tach)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    reported.len() == refused.len() && reported.iter().zip(refused).all(is_same)
}

fn check_all(group: &str, projects: &[Small]) {
    for (name, files, settings, modules, refused) in projects {
        let p = project(&format!("other_tools_tach_{group}_{name}"), files);
        p.write("tach.toml", &tach(settings, modules));
        let (tool, reported) = judged(&p);
        assert_eq!(tool["not_converted"], json!([]), "{name}");
        assert!(
            are_same(&reported, refused),
            "{name}: {reported:?}, and tach {refused:?}"
        );
    }
}

#[test]
fn a_module_imports_those_its_lists_let_it() {
    check_all(
        "lists",
        &[
            (
                "allowed",
                &[("app/web/views.py", "import app.domain\n")],
                "",
                LISTS,
                &[],
            ),
            ("refused", &[ONE_IMPORT], "", LISTS, &REFUSED),
            (
                "refused_without_a_module",
                &[
                    (
                        "app/domain/a.py",
                        "import app.web.plain\nimport app.web.gone\n",
                    ),
                    ("app/web/plain/file.py", ""),
                ],
                "",
                LISTS,
                &["app/domain/a.py:1 app.web", "app/domain/a.py:2 app.web"],
            ),
            (
                "chain",
                &[
                    ("app/domain/a.py", "import app.other\n"),
                    ("app/other.py", "import app.web.views\n"),
                ],
                "",
                LISTS,
                &[],
            ),
            (
                "relative",
                &[(
                    "app/domain/a.py",
                    "from ..web import views\nfrom .. import shared\n",
                )],
                "",
                LISTS,
                &["app/domain/a.py:1 app.web", "app/domain/a.py:2 app.shared"],
            ),
            (
                "in_function",
                &[("app/domain/a.py", "def f():\n    from app import web\n")],
                "",
                LISTS,
                &["app/domain/a.py:2 app.web"],
            ),
            (
                "for_checkers",
                &[("app/domain/a.py", FOR_CHECKERS)],
                "",
                LISTS,
                &[],
            ),
            (
                "for_checkers_too",
                &[("app/domain/a.py", FOR_CHECKERS)],
                "ignore_type_checking_imports = false",
                LISTS,
                &["app/domain/a.py:3 app.web"],
            ),
            (
                "without_a_list",
                &[ONE_IMPORT],
                "",
                r#"{ path = "app.domain" }, { path = "app.web", depends_on = [] }"#,
                &[],
            ),
            (
                "never",
                &[ONE_IMPORT],
                "",
                r#"{ path = "app.domain", depends_on = ["app.web"], cannot_depend_on = ["app.web"] }, { path = "app.web" }"#,
                &REFUSED,
            ),
            (
                "never_alone",
                &[(
                    "app/domain/a.py",
                    "import app.web.views\nimport app.shared\n",
                )],
                "",
                r#"{ path = "app.domain", cannot_depend_on = ["app.web"] }, { path = "app.web" }, { path = "app.shared" }"#,
                &REFUSED,
            ),
            (
                "utility",
                &[("app/domain/a.py", "import app.shared\n")],
                "",
                r#"{ path = "app.domain", depends_on = [] }, { path = "app.shared", utility = true }"#,
                &[],
            ),
            (
                "never_a_utility",
                &[("app/domain/a.py", "import app.shared\n")],
                "",
                r#"{ path = "app.domain", cannot_depend_on = ["app.shared"] }, { path = "app.shared", utility = true }"#,
                &["app/domain/a.py:1 app.shared"],
            ),
            (
                "deprecated",
                &[ONE_IMPORT],
                "",
                r#"{ path = "app.domain", depends_on = [{ path = "app.web", deprecated = true }] }, { path = "app.web" }"#,
                &[],
            ),
            (
                "unchecked",
                &[ONE_IMPORT],
                "",
                r#"{ path = "app.domain", depends_on = [], unchecked = true }, { path = "app.web" }"#,
                &[],
            ),
            (
                "to_the_unchecked",
                &[ONE_IMPORT],
                "",
                r#"{ path = "app.domain", depends_on = [] }, { path = "app.web", unchecked = true }"#,
                &REFUSED,
            ),
            (
                "of_no_module",
                &[
                    ("app/domain/a.py", "import app.other\n"),
                    ("app/other.py", "import app.web.views\n"),
                ],
                "",
                LISTS,
                &[],
            ),
            (
                "bulk",
                &[ONE_IMPORT],
                "",
                r#"{ paths = ["app.domain", "app.shared"], depends_on = [] }, { path = "app.web" }"#,
                &REFUSED,
            ),
            (
                "tests_beside",
                &[("tests/test_a.py", "import app.web.views\n")],
                "",
                r#"{ path = "tests", depends_on = [] }, { path = "app.web" }"#,
                &["tests/test_a.py:1 app.web"],
            ),
        ],
    );
}

#[test]
fn the_innermost_module_of_each_side_decides() {
    check_all(
        "nested",
        &[
            (
                "inner_refused",
                &[("app/domain/a.py", "import app.web.views\nimport app.web\n")],
                "",
                r#"{ path = "app.domain", depends_on = ["app.web"] }, { path = "app.web" }, { path = "app.web.views" }"#,
                &["app/domain/a.py:1 app.web.views"],
            ),
            (
                "inner_allowed",
                &[("app/domain/a.py", "import app.web.views\nimport app.web\n")],
                "",
                r#"{ path = "app.domain", depends_on = ["app.web.views"] }, { path = "app.web" }, { path = "app.web.views" }"#,
                &["app/domain/a.py:2 app.web"],
            ),
            (
                "to_the_inner",
                &[("app/web/a.py", "import app.web.views\n")],
                "",
                r#"{ path = "app.web", depends_on = [] }, { path = "app.web.views" }"#,
                &["app/web/a.py:1 app.web.views"],
            ),
            (
                "to_the_outer",
                &[
                    ("app/web/a.py", "X = 1\n"),
                    ("app/web/views.py", "import app.web.a\nfrom . import a\n"),
                ],
                "",
                r#"{ path = "app.web" }, { path = "app.web.views", depends_on = [] }"#,
                &["app/web/views.py:1 app.web", "app/web/views.py:2 app.web"],
            ),
            (
                "inner_of_its_own",
                &[
                    ("app/web/views.py", "import app.domain\n"),
                    ("app/web/a.py", "import app.domain\n"),
                ],
                "",
                r#"{ path = "app.web", depends_on = ["app.domain"] }, { path = "app.web.views", depends_on = [] }, { path = "app.domain" }"#,
                &["app/web/views.py:1 app.domain"],
            ),
            (
                "three_deep",
                &[
                    ("app/web/admin/__init__.py", ""),
                    ("app/web/admin/forms.py", ""),
                    ("app/web/admin/log.py", ""),
                    (
                        "app/domain/a.py",
                        "import app.web.views\nimport app.web.admin.log\nimport app.web.admin.forms\n",
                    ),
                ],
                "",
                r#"{ path = "app.domain", depends_on = ["app.web.admin"] }, { path = "app.web" }, { path = "app.web.admin" }, { path = "app.web.admin.forms" }"#,
                &[
                    "app/domain/a.py:1 app.web",
                    "app/domain/a.py:3 app.web.admin.forms",
                ],
            ),
            (
                "the_whole_package",
                &[(
                    "app/domain/a.py",
                    "import app.web.views\nimport app\nimport app.domain\n",
                )],
                "",
                r#"{ path = "app", depends_on = [] }, { path = "app.domain", depends_on = [] }"#,
                &["app/domain/a.py:1 app", "app/domain/a.py:2 app"],
            ),
        ],
    );
}

#[test]
fn a_file_tach_excludes_is_no_importer() {
    check_all(
        "exclude",
        &[
            (
                "directory",
                &[
                    ONE_IMPORT,
                    ("app/domain/tests/__init__.py", ""),
                    ("app/domain/tests/t.py", "import app.web.views\n"),
                ],
                r#"exclude = ["tests"]"#,
                LISTS,
                &REFUSED,
            ),
            (
                "nothing",
                &[
                    ("app/domain/tests/__init__.py", ""),
                    ("app/domain/tests/t.py", "import app.web.views\n"),
                ],
                "",
                LISTS,
                &["app/domain/tests/t.py:1 app.web"],
            ),
            (
                "file",
                &[
                    ONE_IMPORT,
                    ("app/domain/test_a.py", "import app.web.views\n"),
                ],
                r#"exclude = ["test_*.py"]"#,
                LISTS,
                &REFUSED,
            ),
            (
                "file_beside_its_stub",
                &[ONE_IMPORT, ("app/domain/a.pyi", "")],
                r#"exclude = ["app/domain/a.py"]"#,
                LISTS,
                &[],
            ),
            (
                "stub_beside_the_file",
                &[ONE_IMPORT, ("app/domain/a.pyi", "")],
                r#"exclude = ["*.pyi"]"#,
                LISTS,
                &REFUSED,
            ),
            (
                "package_alone",
                &[
                    ONE_IMPORT,
                    ("app/domain/__init__.py", "import app.web.views\n"),
                ],
                r#"exclude = ["app/domain/__init__.py"]"#,
                LISTS,
                &REFUSED,
            ),
            (
                "whole_module",
                &[ONE_IMPORT],
                r#"exclude = ["app/domain"]"#,
                LISTS,
                &[],
            ),
            (
                "to_it",
                &[ONE_IMPORT],
                r#"exclude = ["app/web/"]"#,
                LISTS,
                &REFUSED,
            ),
            (
                "in_a_module_inside",
                &[
                    ("app/domain/inner/__init__.py", "import app.web.views\n"),
                    (
                        "app/domain/inner/tests/__init__.py",
                        "import app.web.views\n",
                    ),
                ],
                r#"exclude = ["**/tests"]"#,
                r#"{ path = "app.domain", depends_on = [] }, { path = "app.domain.inner", depends_on = [] }, { path = "app.web" }"#,
                &["app/domain/inner/__init__.py:1 app.web"],
            ),
        ],
    );
}

#[test]
fn a_layer_imports_those_below_it() {
    check_all(
        "layers",
        &[
            (
                "up",
                &[ONE_IMPORT],
                TWO_LAYERS,
                r#"{ path = "app.web", layer = "top" }, { path = "app.domain", layer = "low" }"#,
                &REFUSED,
            ),
            (
                "up_with_a_list",
                &[ONE_IMPORT],
                TWO_LAYERS,
                r#"{ path = "app.web", layer = "top", utility = true }, { path = "app.domain", layer = "low", depends_on = ["app.web"] }"#,
                &REFUSED,
            ),
            (
                "down",
                &[("app/web/views.py", "import app.domain\n")],
                TWO_LAYERS,
                r#"{ path = "app.web", layer = "top", depends_on = [], cannot_depend_on = ["app.domain"] }, { path = "app.domain", layer = "low" }"#,
                &[],
            ),
            (
                "down_by_the_list",
                &[("app/web/views.py", "import app.domain\nimport app.shared\n")],
                "layers_explicit_depends_on = true\nlayers = [\"top\", \"low\"]",
                r#"{ path = "app.web", layer = "top", depends_on = [] }, { path = "app.domain", layer = "low" }, { path = "app.shared", layer = "low", utility = true }"#,
                &["app/web/views.py:1 app.domain"],
            ),
            (
                "same",
                &[("app/domain/a.py", "import app.shared\n")],
                TWO_LAYERS,
                r#"{ path = "app.domain", layer = "low" }, { path = "app.shared", layer = "low" }"#,
                &[],
            ),
            (
                "same_by_the_list",
                &[("app/domain/a.py", "import app.shared\n")],
                TWO_LAYERS,
                r#"{ path = "app.domain", layer = "low", depends_on = [] }, { path = "app.shared", layer = "low" }"#,
                &["app/domain/a.py:1 app.shared"],
            ),
            (
                "to_no_layer",
                &[(
                    "app/domain/a.py",
                    "import app.shared\nimport app.web.views\n",
                )],
                TWO_LAYERS,
                r#"{ path = "app.domain", layer = "low" }, { path = "app.shared" }, { path = "app.web", layer = "top" }"#,
                &["app/domain/a.py:2 app.web"],
            ),
            (
                "inside_a_higher_one",
                &[
                    ("app/web/views.py", "from app.web import a\n"),
                    ("app/web/a.py", "import app.web.views\n"),
                ],
                TWO_LAYERS,
                r#"{ path = "app.web", layer = "top" }, { path = "app.web.views", layer = "low" }"#,
                &["app/web/views.py:1 app.web"],
            ),
        ],
    );
}

/// The imports docs/contracts/migrating.md names that heki reports and tach takes.
#[test]
fn heki_and_tach_differ_where_the_page_says_so() {
    let not_for_checkers = "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    pass\nelse:\n    import app.web.views\n";
    let excluded = "exclude = [\"app/web/views.py\"]";
    let not_local = "rules = { local_imports = \"off\" }";
    let by_name = "import importlib\nimportlib.import_module(\"app.web.views\")\n";
    for (name, text, settings) in [
        ("ignored", "import app.web.views  # tach-ignore\n", ""),
        ("by_name", by_name, ""),
        ("not_for_checkers", not_for_checkers, ""),
        ("excluded_file", ONE_IMPORT.1, excluded),
        ("local", "def f():\n    import app.web.views\n", not_local),
        ("top_directory", "import lib\n", ""),
    ] {
        let p = project(
            &format!("other_tools_tach_differs_{name}"),
            &[(ONE_IMPORT.0, text), ("lib/file.py", "")],
        );
        let modules = format!("{LISTS}, {{ path = \"lib\" }}");
        p.write("tach.toml", &tach(settings, &modules));
        assert!(!judged(&p).1.is_empty(), "{name}");
    }
}

/// tach judges `app.web.other` by its path, and heki what the package gives that name to.
#[test]
fn a_name_the_package_binds_itself_is_an_import_of_the_package() {
    let modules = r#"{ path = "app.domain", depends_on = [] }, { path = "app.web" }, { path = "app.web.other" }"#;
    for (name, init) in [
        ("module", ""),
        ("bound", "from json import loads as other\n"),
    ] {
        let p = project(
            &format!("other_tools_tach_named_{name}"),
            &[
                ("app/domain/a.py", "from app.web import other\n"),
                ("app/web/__init__.py", init),
                ("app/web/other.py", ""),
            ],
        );
        p.write("tach.toml", &tach("", modules));
        assert_eq!(judged(&p).1.len(), 1, "{name}");
        // The package alone is allowed.
        p.write(
            "tach.toml",
            &tach("", &modules.replace("[]", "[\"app.web\"]")),
        );
        let is_refused = name == "module";
        assert_eq!(judged(&p).1.len(), usize::from(is_refused), "{name}");
    }
}

/// The table of each module names what changes the answer of the module around it, and no more.
#[test]
fn a_table_names_a_module_where_the_answer_changes() {
    let files = [
        ("app/web/admin/__init__.py", ""),
        ("app/web/admin/forms.py", ""),
        ("app/web/tests/__init__.py", ""),
        ("app/web/tests/test_a.py", ""),
        ("app/web/test_b.py", ""),
        ("other.py", ""),
    ];
    let p = project("other_tools_tach_tables", &files);
    let modules = r#"
        { path = "app", depends_on = ["other"] },
        { path = "app.domain", depends_on = ["app.web.admin"] },
        { path = "app.web", depends_on = ["app.web.views"] },
        { path = "app.web.views" },
        { path = "app.web.admin" },
        { path = "app.web.admin.forms" },
        { path = "other", unchecked = true, depends_on = [] },
    "#;
    let settings = "ignore_type_checking_imports = false\nexclude = [\"tests\", \"**/test_*.py\"]";
    p.write("tach.toml", &tach(settings, modules));
    let report = recommended(&p);
    let tables: Vec<Value> = (converted(&report).iter())
        .map(|w| w["entry"].clone())
        .collect();
    let table = |name: &str, exclude: Value, forbid: Value, allow: Value| {
        let importers = name.trim_end_matches(" (2)");
        let mut table = json!({
            "name": format!("dependencies of {name}"),
            "importers": [format!("{importers}.*")],
            "exclude": exclude,
            "forbid-imports": forbid,
            "allow-imports": allow,
            "type-checking": "report",
        });
        table
            .as_object_mut()
            .unwrap()
            .retain(|_, value| *value != json!([]));
        table
    };
    let of_web = json!([
        "app.web.admin.*",
        "app.web.test_b.*",
        "app.web.tests.*",
        "app.web.views.*"
    ]);
    assert_eq!(
        json!(tables),
        json!([
            table(
                "app",
                json!(["app.domain.*", "app.web.*"]),
                json!(["app.domain.*", "app.web.*"]),
                json!([])
            ),
            table(
                "app.domain",
                json!([]),
                json!(["app.*", "other.*"]),
                json!(["app.domain.*", "app.web.admin.*"])
            ),
            table(
                "app.domain (2)",
                json!([]),
                json!(["app.web.admin.forms.*"]),
                json!([])
            ),
            table(
                "app.web",
                of_web.clone(),
                json!(["app.*", "other.*"]),
                json!(["app.web.*"])
            ),
            table(
                "app.web (2)",
                of_web.clone(),
                json!(["app.web.admin.*"]),
                json!([])
            ),
        ])
    );
    // Two tables of a module are parts of one contract.
    assert_eq!(report["other_tool"]["contracts"], 3);
    let (_, out, _) = p.heki(&["recommend"]);
    let counted = "5 parts of the 3 contract(s) of tach.toml (tach): ";
    assert!(out.contains(counted), "{out}");
}

/// The project, its settings and its modules, what `heki recommend` leaves to tach, and how many
/// tables it writes.
type Left<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)], usize);

#[test]
fn what_stays_with_tach_is_named_with_the_reason() {
    let beside = r#"{ path = "app.web" }, { path = "app.shared", depends_on = [] }"#;
    let with = |module: &str| format!("{module}, {beside}");
    let projects: [Left; 18] = [
        (
            "settings",
            "exact = true\nroot_module = \"allow\"\nforbid_circular_dependencies = true\n\
             include_string_imports = true\nplugins = { django = { settings_module = \"s\" } }\n\
             interfaces = [{ expose = [\"views\"], from = [\"app.web\"] }]\n\
             rules = { local_imports = \"warn\", unnecessary_dependencies = \"off\" }",
            LISTS,
            &[
                ("exact", "dependencies that no import uses"),
                (
                    "forbid_circular_dependencies",
                    "IMP101 reports import cycles",
                ),
                ("include_string_imports", "modules named in strings"),
                ("interfaces", "the names a module exposes"),
                ("plugins", "the models of Django"),
                ("root_module", "the modules the file does not name"),
                (
                    "local_imports",
                    "heki reports the imports in functions as any other",
                ),
            ],
            3,
        ),
        (
            "of_modules",
            "",
            &with(
                r#"{ path = "app.domain", depends_on = [], strict = true, visibility = ["app.web"], depends_on_external = ["numpy"], cannot_depend_on_external = ["numpy"] }"#,
            ),
            &[
                ("cannot_depend_on_external", "`tach check-external`"),
                ("depends_on_external", "`tach check-external`"),
                ("strict", "the names a module exposes"),
                ("visibility", "who may depend on a module"),
            ],
            2,
        ),
        (
            "nothing_allowed",
            "respect_gitignore = false",
            &with(r#"{ path = "app.domain", visibility = [], depends_on_external = [] }"#),
            &[
                ("respect_gitignore", "the files Git ignores"),
                ("depends_on_external", "`tach check-external`"),
                ("visibility", "who may depend on a module"),
            ],
            1,
        ),
        (
            "unset",
            "exact = false\nroot_module = \"ignore\"\ninterfaces = []\nplugins = {}\n\
             respect_gitignore = true\nrules = { local_imports = \"error\" }",
            &with(
                r#"{ path = "app.domain", depends_on = [], strict = false, visibility = ["*"], cannot_depend_on_external = [] }"#,
            ),
            &[],
            2,
        ),
        (
            "gone",
            "",
            &with(r#"{ path = "app.domain", depends_on = ["app.old"] }, { path = "app.old" }"#),
            &[("app.old", "heki finds no such module")],
            2,
        ),
        (
            "glob_dependency",
            "",
            &with(r#"{ path = "app.domain", depends_on = ["app.we*"] }"#),
            &[("app.domain", "the glob `app.we*`; not supported yet")],
            1,
        ),
        (
            "glob_never",
            "",
            &with(r#"{ path = "app.domain", cannot_depend_on = ["app.{web,shared}"] }"#),
            &[(
                "app.domain",
                "the glob `app.{web,shared}`; not supported yet",
            )],
            1,
        ),
        (
            "glob_path",
            "",
            &with(r#"{ path = "app.dom*", depends_on = [] }"#),
            &[("modules", "the glob `app.dom*`; not supported yet")],
            0,
        ),
        (
            "closed_layer",
            "layers = [\"top\", { name = \"low\", closed = true }]",
            LISTS,
            &[("modules", "the closed layer `low`; not supported yet")],
            0,
        ),
        (
            "two_source_roots",
            "source_roots = [\".\", \"tools\"]",
            LISTS,
            &[("modules", "2 `source_roots`; not supported yet")],
            0,
        ),
        (
            "glob_source_root",
            "source_roots = [\"packages/*\"]",
            LISTS,
            &[("modules", "the glob `packages/*`; not supported yet")],
            0,
        ),
        (
            "source_root_without_a_file",
            "source_roots = [\"sources\"]",
            LISTS,
            &[(
                "modules",
                "tach judges no file of these below `source_roots = [\"sources\"]`",
            )],
            0,
        ),
        (
            "source_root_of_another_file",
            "source_roots = [\"docs\"]",
            LISTS,
            &[(
                "modules",
                "tach judges no file of these below `source_roots = [\"docs\"]`",
            )],
            0,
        ),
        (
            "all_gone",
            "",
            r#"{ path = "app.old", depends_on = [] }"#,
            &[("app.old", "heki finds no such module")],
            0,
        ),
        (
            "unknown_key",
            "mystery = 1",
            LISTS,
            &[("mystery", "heki has no key for it")],
            3,
        ),
        (
            "unknown_key_of_a_module",
            "",
            &with(r#"{ path = "app.domain", depends_on = [], mystery = 1 }"#),
            &[("app.domain", "heki has no key for `mystery`")],
            1,
        ),
        (
            "of_no_module",
            "root_module = \"forbid\"",
            &with(r#"{ path = "<root>", depends_on = [] }"#),
            &[("root_module", "the modules the file does not name")],
            1,
        ),
        (
            "domain_file",
            "",
            LISTS,
            &[(
                "modules",
                "app/shared/tach.domain.toml declares more; not supported yet",
            )],
            0,
        ),
    ];
    for (name, settings, modules, left, tables) in projects {
        let p = project(&format!("other_tools_tach_left_{name}"), &[]);
        p.write("tach.toml", &tach(settings, modules));
        match name {
            "domain_file" => p.write("app/shared/tach.domain.toml", "[root]\ndepends_on = []\n"),
            "source_root_of_another_file" => p.write("docs/conf.py", ""),
            _ => &p,
        };
        let report = recommended(&p);
        let named: Vec<Value> = (left.iter())
            .map(|(name, why)| json!({"name": name, "why": why}))
            .collect();
        assert_eq!(
            report["other_tool"]["not_converted"],
            json!(named),
            "{name}"
        );
        assert_eq!(converted(&report).len(), tables, "{name}");
    }
}

#[test]
fn a_module_heki_cannot_parse_stays_with_tach() {
    let p = project("other_tools_tach_broken", &[("app/broken.py", "def (:\n")]);
    let modules = r#"{ path = "app.broken", depends_on = [] }, { path = "app.web" }"#;
    p.write("tach.toml", &tach("", modules));
    let (_, out, err) = p.heki(&["recommend", "--all"]);
    let left = "Keep tach in CI for: `app.broken` (heki finds no such module).";
    assert!(out.contains(left), "{out}{err}");
}

#[test]
fn a_file_with_too_many_modules_stays_with_tach() {
    let p = project("other_tools_tach_too_many", &[]);
    let modules: String = (0..=300)
        .map(|i| format!("{{ path = \"app.m{i}\", depends_on = [] }},"))
        .collect();
    p.write("tach.toml", &tach("", &modules));
    let left = json!([{"name": "modules", "why": "301 modules; heki converts at most 300"}]);
    assert_eq!(recommended(&p)["other_tool"]["not_converted"], left);
}

/// tach names the modules from its own source root. Where heki names a file of them otherwise, no
/// table says what the file does.
#[test]
fn the_source_root_of_tach_names_the_modules_as_heki_does() {
    let below = |dir: &str, imported: &str| {
        let p = Project::new(&format!("other_tools_tach_{dir}_{imported}"));
        for package in ["lib", "other"] {
            p.write(&format!("{dir}/{package}/__init__.py"), "");
        }
        p.write(&format!("{dir}/lib/a.py"), &format!("import {imported}\n"));
        p
    };
    let modules = r#"{ path = "lib", depends_on = [] }, { path = "other" }"#;
    // heki proposes the source root `backend`, and tries the tables under it.
    for (dir, root) in [("src", "src"), ("src", "./src/"), ("backend", "backend")] {
        let p = below(dir, "other");
        let settings = format!("source_roots = [\"{root}\"]");
        p.write("tach.toml", &tach(&settings, modules));
        let (tool, reported) = judged(&p);
        assert_eq!(tool["not_converted"], json!([]), "{root}");
        assert_eq!(reported, [format!("{dir}/lib/a.py:1 other")], "{root}");
    }
    // Without the source root in the file, tach finds `src.lib`, and heki finds `lib`: also where
    // the root holds packages with these names, whose files tach judges alone.
    let why = "`source_roots = [\".\"]` makes src/lib/__init__.py the module `src.lib`, and heki \
               names it `lib`";
    let left = json!([{"name": "modules", "why": why}]);
    for (imported, modules, more) in [
        ("src.other", &*modules.replace("= \"", "= \"src."), None),
        ("other", modules, None),
        ("lib.a", modules, Some("lib/b.py")),
    ] {
        let p = below("src", imported);
        if let Some(file) = more {
            p.write(file, "X = 1\n");
        }
        p.write("tach.toml", &tach("", modules));
        let not_converted = &recommended(&p)["other_tool"]["not_converted"];
        assert_eq!(*not_converted, left, "{imported}");
    }
}

/// tach takes the project itself by its whole path too.
#[test]
#[cfg(unix)]
fn the_source_root_may_be_the_path_of_the_project() {
    let p = project("other_tools_tach_whole_path", &[ONE_IMPORT]);
    let root = std::fs::canonicalize(&p.dir).unwrap();
    let settings = format!("source_roots = [\"{}\"]", root.display());
    p.write("tach.toml", &tach(&settings, LISTS));
    let (tool, reported) = judged(&p);
    assert_eq!(tool["not_converted"], json!([]));
    assert!(are_same(&reported, &REFUSED), "{reported:?}");
}

/// A project with one module whose list holds, and one with an import that crosses its list.
fn two_modules(name: &str) -> Project {
    let p = project(name, &[ONE_IMPORT]);
    p.write("tach.toml", &tach("exact = true", LISTS));
    p
}

#[test]
fn init_writes_the_tables_and_says_who_keeps_the_lists() {
    let p = two_modules("other_tools_tach_init");
    let (code, _, err) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{err}");
    let config = p.read("heki.toml");
    let upkeep = "# A new module of the project goes into the lists by hand.\n";
    for text in [
        &*format!("{upkeep}[[import-boundaries]]\nname = \"dependencies of app.shared\"\n"),
        &*format!("# {upkeep}# [[import-boundaries]]\n# name = \"dependencies of app.domain\"\n"),
    ] {
        assert!(config.contains(text), "{text}\n{config}");
    }
    assert_eq!(config.matches(upkeep).count(), 2, "{config}");
    for text in [
        "heki.toml holds 3 of the 4 contract(s) of tach.toml: 2 enabled, 1 commented out because \
         imports cross them now, such as app/domain/a.py:1, which leads to app.web.views.",
        "heki also counts `importlib.import_module` with a literal name and the imports a \
         `# tach-ignore` comment accepts, which tach does not. Keep `tach check` in CI until you \
         have decided on those.",
        "Keep tach in CI for: `exact` (dependencies that no import uses).",
    ] {
        assert!(err.contains(text), "{text}\n{err}");
    }
    assert_eq!(p.check(&[]).0, 0);
    assert_eq!(p.read("tach.toml"), tach("exact = true", LISTS));
    // The comments become the comment and the table they were.
    let uncommented: String = (config.lines())
        .map(|line| format!("{}\n", line.strip_prefix("# ").unwrap_or(line)))
        .skip_while(|line| *line != upkeep)
        .take_while(|line| !line.trim().is_empty())
        .collect();
    p.write("heki.toml", &uncommented);
    let (code, out, err) = p.check(&["--select", "IMP201"]);
    assert_eq!(code, 1, "{uncommented}\n{out}{err}");
}

#[test]
fn recommend_prints_the_tables_with_all() {
    let p = two_modules("other_tools_tach_recommend");
    let (_, screen, _) = p.heki(&["recommend"]);
    let line = "  4 contract(s) of tach.toml (tach): 2 hold, imports cross 1, 1 not converted. \
                heki recommend --all prints them as import-boundaries\n";
    assert!(screen.contains(line), "{screen}");
    let (_, all, _) = p.heki(&["recommend", "--all"]);
    for text in [
        "  4 contract(s) of tach.toml\n  Keep tach in CI for: `exact` (dependencies that no \
         import uses).\n",
        "  `dependencies of app.domain` of tach.toml\n",
    ] {
        assert!(all.contains(text), "{text}\n{all}");
    }
    let upkeep = all.matches("# A new module of the project goes into the lists by hand.");
    assert_eq!(upkeep.count(), 2, "{all}");
}

#[test]
fn of_two_tools_the_contracts_of_import_linter_are_converted() {
    let p = two_modules("other_tools_tach_and_import_linter");
    p.write(".importlinter", &linter("", super::FORBIDDEN));
    let note = "note: heki converts the contracts of import-linter, and leaves those of tach in \
                tach.toml out\n";
    for command in [&["recommend"][..], &["init", "--yes", "--dry-run"]] {
        let (code, _, err) = p.heki(command);
        assert_eq!((code, err.matches(note).count()), (0, 1), "{err}");
    }
    let tool = &recommended(&p)["other_tool"];
    assert_eq!(
        (&tool["tool"], &tool["contracts"]),
        (&json!("import-linter"), &json!(1))
    );
    // One whose file it cannot read has no contract to convert.
    p.write(".importlinter", "[importlinter]\n");
    let (_, _, err) = p.heki(&["recommend"]);
    assert!(err.starts_with("warning: .importlinter: "), "{err}");
    assert_eq!(recommended(&p)["other_tool"]["tool"], "tach");
}

#[test]
fn the_file_is_the_one_tach_reads() {
    let p = project("other_tools_tach_pyproject", &[ONE_IMPORT]);
    let in_pyproject = format!("[tool.tach]\nmodules = [{LISTS}]\n");
    p.write("pyproject.toml", &in_pyproject);
    let report = recommended(&p);
    assert_eq!(report["other_tool"]["file"], "pyproject.toml");
    assert_eq!(converted(&report).len(), 3);
    // A `tach.toml` comes first.
    p.write(
        "tach.toml",
        &tach(
            "",
            r#"{ path = "app.shared", depends_on = [] }, { path = "app.web" }"#,
        ),
    );
    let report = recommended(&p);
    assert_eq!(report["other_tool"]["file"], "tach.toml");
    assert_eq!(converted(&report).len(), 1);
    // One without a module declares nothing, and tach reads no other file.
    p.write("tach.toml", "exclude = [\"tests\"]\n");
    let (code, _, err) = p.heki(&["recommend"]);
    assert_eq!((code, err.contains("tach")), (0, false), "{err}");
    assert_eq!(recommended(&p)["other_tool"], Value::Null);
    // A module may be in a file below it alone.
    p.write("app/tach.domain.toml", "[[modules]]\npath = \"domain\"\n");
    let report = recommended(&p);
    let why = "app/tach.domain.toml declares more; not supported yet";
    assert_eq!(report["other_tool"]["file"], "tach.toml");
    let left = json!([{"name": "modules", "why": why}]);
    assert_eq!(report["other_tool"]["not_converted"], left);
    assert!(converted(&report).is_empty());
}

#[test]
fn a_file_tach_cannot_read_is_a_warning() {
    for (text, says) in [
        ("exact = true\nmodules = [\n", "tach.toml:2: "),
        (
            "modules = 1\n",
            "tach.toml: invalid type: integer `1`, expected a sequence",
        ),
        (
            "modules = [{ path = 1 }]\n",
            "tach.toml: invalid type: integer `1`, expected a string",
        ),
        ("exact = true\nexact = true\n", "tach.toml:2: duplicate key"),
    ] {
        let p = project("other_tools_tach_unreadable", &[ONE_IMPORT]);
        p.write("tach.toml", text);
        let (code, _, err) = p.heki(&["recommend"]);
        assert_eq!(code, 0, "{err}");
        let line = err.lines().find(|l| l.starts_with("warning: ")).unwrap();
        assert!(line.starts_with(&format!("warning: {says}")), "{line}");
        assert!(
            line.ends_with(", so heki converts no contract of tach"),
            "{line}"
        );
    }
}

#[test]
fn a_file_of_tach_below_the_root_is_only_named() {
    let p = Project::new("other_tools_tach_below");
    for (path, text) in PLAIN {
        p.write(&format!("api/{path}"), text);
    }
    p.write("api/tach.toml", &tach("", LISTS));
    let (_, _, err) = p.heki(&["recommend"]);
    let note = "note: api/tach.toml holds contracts of tach: to convert them, run `heki recommend \
                --all` in api/, ";
    assert_eq!(err.matches(note).count(), 1, "{err}");
    assert_eq!(recommended(&p)["other_tool"], Value::Null);
}
