//! The `layers` and `independence` contracts of import-linter, with its verdict beside each small
//! project.

use super::common::Project;
use super::{
    BROKEN, CHAIN, Crossed, Holds, KEPT, Left, ONE_IMPORT, Small, check_all, converted, linter,
    project, recommended,
};
use serde_json::{Value, json};

/// `app.web` is above `app.domain`.
const LAYERS: &str = "type = layers\nlayers =\n    app.web\n    app.domain\n";
/// `app.plugins` has the packages `a`, `b` and `c`; `c` has no `y`.
const PLUGINS: [(&str, &str); 9] = [
    ("app/plugins/__init__.py", ""),
    ("app/plugins/a/__init__.py", ""),
    ("app/plugins/a/x.py", ""),
    ("app/plugins/a/y.py", ""),
    ("app/plugins/b/__init__.py", ""),
    ("app/plugins/b/x.py", ""),
    ("app/plugins/b/y.py", "import app.plugins.a.x\n"),
    ("app/plugins/c/__init__.py", ""),
    ("app/plugins/c/x.py", ""),
];
/// `app.plugins.a.y` imports the layer above it.
const UP_IN_A: (&str, &str) = ("app/plugins/a/y.py", "import app.plugins.a.x\n");

fn inside(containers: &str) -> String {
    format!("type = layers\ncontainers =\n    {containers}\nlayers =\n    (x)\n    (y)\n")
}

#[test]
fn a_lower_layer_reaches_no_higher_one() {
    let ignored = format!("{LAYERS}ignore_imports = app.shared.u -> app.web.views\n");
    let layers = |rest: &str| format!("type = layers\nlayers =\n    app.web\n    {rest}\n");
    let shared = [("app/shared/u.py", "import app.domain\n")];
    let through_app = [
        ("app/__init__.py", "import app.web.views\n"),
        ("app/domain/a.py", "import app\n"),
    ];
    let plugins = [&PLUGINS[..], &[UP_IN_A]].concat();
    let each = inside("app.plugins.*");
    let each_ignored = format!("{each}ignored_imports = app.plugins.a.y -> app.plugins.a.x\n");
    let beside = each.replace("(x)\n    (y)", "(x) | (y)");
    let beside_up = [
        &PLUGINS[..],
        &[("app/plugins/a/x.py", "import app.plugins.a.y\n")],
    ]
    .concat();
    let projects: [Small; 19] = [
        (
            "down",
            &[("app/web/forms.py", "import app.domain\n")],
            "",
            LAYERS,
            KEPT,
            Holds,
        ),
        ("up", &[ONE_IMPORT], "", LAYERS, BROKEN, Crossed),
        ("up_chain", &CHAIN, "", LAYERS, BROKEN, Crossed),
        ("ignored_chain", &CHAIN, "", &ignored, KEPT, Holds),
        (
            "through_the_package_around",
            &through_app,
            "",
            LAYERS,
            BROKEN,
            Left(
                "an import of a package by the code inside it leads to `app.web.views`, and heki \
                 does not follow such an import",
            ),
        ),
        (
            "together",
            &shared,
            "",
            &layers("app.domain : app.shared"),
            KEPT,
            Holds,
        ),
        (
            "container",
            &[ONE_IMPORT],
            "",
            "type = layers\ncontainers = app\nlayers =\n    web\n    domain\n",
            BROKEN,
            Crossed,
        ),
        (
            "optional_gone",
            &[],
            "",
            &layers("(app.gone)\n    app.domain"),
            KEPT,
            Holds,
        ),
        (
            "optional_there",
            &[ONE_IMPORT],
            "",
            &layers("(app.domain)"),
            BROKEN,
            Crossed,
        ),
        (
            "one_left",
            &[],
            "",
            &layers("(app.gone)"),
            KEPT,
            Left("fewer than two of its layers are there"),
        ),
        (
            "gone",
            &[],
            "",
            &layers("app.gone"),
            BROKEN,
            Left(
                "`layers` entry `app.gone.*` of import-boundaries `c` names no module in the \
                 analyzed files",
            ),
        ),
        (
            "wildcard_in_a_layer",
            &[],
            "",
            &layers("app.*"),
            BROKEN,
            Left("`app.*` names no module"),
        ),
        ("each_container", &PLUGINS, "", &each, KEPT, Holds),
        ("up_in_one_container", &plugins, "", &each, BROKEN, Crossed),
        // The key asks for the import in one of the containers.
        ("ignored_in_one", &plugins, "", &each_ignored, KEPT, Holds),
        ("beside_in_each", &PLUGINS, "", &beside, KEPT, Holds),
        ("beside_in_one", &plugins, "", &beside, BROKEN, Crossed),
        (
            "beside_the_other_way",
            &beside_up,
            "",
            &beside,
            BROKEN,
            Crossed,
        ),
        (
            "two_wildcards",
            &PLUGINS,
            "",
            &inside("app.*.*"),
            KEPT,
            Left("`app.*.*.x`; heki takes one `*` there"),
        ),
    ];
    check_all("layers", &projects);
}

#[test]
fn independent_packages_reach_none_of_the_others() {
    let apart =
        |more: &str| format!("type = independence\nmodules =\n    app.domain\n    app.web\n{more}");
    let two = apart("");
    let ignored = apart("ignored_imports = app.shared.u -> app.web.views\n");
    let with_one_import = [&PLUGINS[..6], &[ONE_IMPORT]].concat();
    check_all(
        "independence",
        &[
            ("apart", &[], "", &two, KEPT, Holds),
            ("direct", &[ONE_IMPORT], "", &two, BROKEN, Crossed),
            ("chain", &CHAIN, "", &two, BROKEN, Crossed),
            (
                "chain_through_a_third",
                &CHAIN,
                "",
                &apart("    app.shared\n"),
                BROKEN,
                Crossed,
            ),
            ("ignored_chain", &CHAIN, "", &ignored, KEPT, Holds),
            (
                "alone",
                &[],
                "",
                "type = independence\nmodules = app.web\n",
                KEPT,
                Left("it names `app.web` alone"),
            ),
            (
                "wildcard",
                &PLUGINS,
                "",
                "type = independence\nmodules = app.plugins.*\n",
                BROKEN,
                Crossed,
            ),
            (
                "wildcard_and_two_packages",
                &with_one_import,
                "",
                "type = independence\nmodules =\n    app.plugins.*\n    app.web\n    app.domain\n",
                BROKEN,
                Crossed,
            ),
            (
                "wildcard_of_any_script",
                &[
                    PLUGINS[0],
                    ("app/plugins/\u{68da}.py", ""),
                    (
                        "app/plugins/\u{5009}\u{5eab}.py",
                        "import app.plugins.\u{68da}\n",
                    ),
                ],
                "",
                "type = independence\nmodules = app.plugins.*\n",
                BROKEN,
                Crossed,
            ),
            (
                "wildcard_apart",
                &with_one_import,
                "",
                "type = independence\nmodules = app.plugins.*\n",
                KEPT,
                Holds,
            ),
        ],
    );
}

/// Three contracts in five tables, and what none of them says.
fn in_parts(name: &str) -> Project {
    let p = project(name, &[&PLUGINS[..], &[UP_IN_A, ONE_IMPORT]].concat());
    let order = "type = layers\nlayers =\n    app.web | app.domain\n    app.shared\n";
    let contracts = [
        ("order", order.to_owned()),
        ("inside", inside("app.plugins.*")),
        (
            "each",
            inside("app.plugins.a\n    app.plugins.b") + "exhaustive = True\n",
        ),
    ];
    let contracts = contracts.map(|(name, contract)| {
        format!("[importlinter:contract:{name}]\nname = {name}\n{contract}")
    });
    p.write(
        ".importlinter",
        &format!(
            "[importlinter]\nroot_package = app\n{}",
            contracts.join("\n")
        ),
    );
    p
}

#[test]
fn a_contract_of_several_tables_names_each() {
    let p = in_parts("other_tools_parts");
    let tables = |report: &Value| -> Vec<Value> {
        let walls = converted(report).into_iter().map(|wall| {
            let (entry, crossings) = (&wall["entry"], wall["crossings"].as_array().unwrap());
            let listed = [&entry["layers"], &entry["independent"]];
            let paths: Vec<&Value> = crossings.iter().map(|c| &c["path"]).collect();
            json!([
                entry["name"],
                listed,
                entry["reach"],
                wall["modules"],
                paths
            ])
        });
        walls.collect()
    };
    let expected = json!([
        [
            "order",
            [[{ "modules": ["app.web.*", "app.domain.*"] }, "app.shared.*"], null],
            "all",
            1,
            []
        ],
        [
            "order, layer 1",
            [null, ["app.web.*", "app.domain.*"]],
            "all",
            4,
            ["app/domain/a.py"]
        ],
        [
            "inside",
            [["app.plugins.{name}.x.*", "app.plugins.{name}.y.*"], null],
            "all",
            2,
            ["app/plugins/a/y.py"]
        ],
        [
            "each in app.plugins.a",
            [["app.plugins.a.x.*", "app.plugins.a.y.*"], null],
            "all",
            1,
            ["app/plugins/a/y.py"]
        ],
        [
            "each in app.plugins.b",
            [["app.plugins.b.x.*", "app.plugins.b.y.*"], null],
            "all",
            1,
            []
        ],
    ]);
    let report = recommended(&p);
    assert_eq!(json!(tables(&report)), expected);
    let left = json!([{
        "name": "each",
        "why": "its `exhaustive`; `heki inspect --contracts` lists the modules in no layer"
    }]);
    let tool = &report["other_tool"];
    assert_eq!(
        (&tool["contracts"], &tool["not_converted"]),
        (&json!(3), &left)
    );

    // A table of the configuration that stands for three contracts moves the places of these.
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"own\"\nimporters = [\"app.plugins.{plugin}.*\"]\n\
         forbid-imports = [\"app.web.*\"]\n",
    );
    assert_eq!(json!(tables(&recommended(&p))), expected);
}

#[test]
fn the_parts_of_a_contract_are_counted() {
    let p = in_parts("other_tools_parts_counted");
    let (code, out, err) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{out}{err}");
    let line = "heki.toml holds 5 of the 6 parts of the 3 contract(s) of .importlinter: 2 enabled, \
                3 commented out because imports cross them now, such as app/domain/a.py:1, which \
                leads to app.web.";
    assert!(err.lines().any(|l| l == line), "{err}");
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    p.write(UP_IN_A.0, "");
    let (code, out, err) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{out}{err}");
    let (_, screen, _) = p.heki(&["recommend"]);
    let line = "  6 parts of the 3 contract(s) of .importlinter (import-linter): 0 hold, imports \
                cross 1, 1 not converted, 4 declared already.";
    assert!(screen.contains(line), "{screen}");
}

/// heki reads a name with more values than it takes as an error, which would end the trial. The
/// modules it cannot parse are values too.
#[test]
fn a_container_with_too_many_packages_is_not_converted() {
    let p = project("other_tools_many_packages", &PLUGINS);
    for i in 0..253 {
        p.write(&format!("app/plugins/m{i}.py"), "");
    }
    p.write("app/plugins/broken.py", "def (\n");
    p.write(".importlinter", &linter("", &inside("app.plugins.*")));
    let report = recommended(&p);
    let why = "`{name}` of import-boundaries `c` stands for 257 values in the analyzed files, more \
               than 256";
    assert_eq!(
        report["other_tool"]["not_converted"],
        json!([{ "name": "c", "why": why }])
    );
}
