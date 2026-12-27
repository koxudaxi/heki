//! Dotted call targets (`pkg.Kind`, `pkg.[Kfmh]*`) naming the names a module binds to
//! definitions of other modules, read or called through the module object (`pkg.Kind.A`),
//! end to end through the real binary: judged at the access, not at the definition the name
//! resolves to.

mod common;

use common::Project;
use serde_json::Value;

type Report = (String, u64, String, String);

/// `(path, line, code, message)` of every report of `p`, sorted, and the warnings on stderr.
fn run(p: &Project) -> (Vec<Report>, Vec<String>) {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = common::of_rules(serde_json::from_str(&stdout).unwrap());
    let mut out: Vec<Report> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().replace('\\', "/"),
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    let warnings = stderr
        .lines()
        .filter(|l| l.starts_with("error: `targets` entry"))
        .map(str::to_owned)
        .collect();
    (out, warnings)
}

const USE: &str = r#"import pkg.fmt


def through_root():
    return pkg.Kind.A


def direct():
    from pkg.enums import Kind

    return Kind.A


def imported_from_root():
    from pkg import Kind

    return Kind.A


def submodule():
    return pkg.fmt.X


def own_definition():
    return pkg.helper()
"#;

const CALLS: &str = r#"import pkg as root
from pkg.enums import Box


def through_alias():
    return root.Kind.A


def called():
    return root.make()


def constructed():
    return root.Kind(1)


def handed():
    return [root.Kind]


def on_objects():
    Box.create()
    return Box().run()
"#;

fn project(name: &str, targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT204"]

[[tool.heki.call-owners]]
name = "root-name"
targets = [{targets}]
forbidden-callers = ["pkg.use", "pkg.calls"]
references = "all"
attribution = "lexical"
"#
        ),
    )
    .write(
        "pkg/__init__.py",
        "from pkg.enums import Kind as Kind\nfrom pkg.enums import make as make\n\n\ndef helper():\n    return 1\n",
    )
    .write(
        "pkg/enums.py",
        "import enum\n\n\nclass Kind(enum.Enum):\n    A = 1\n\n\ndef make():\n    return Kind.A\n\n\nclass Box:\n    @classmethod\n    def create(cls):\n        return cls()\n\n    def run(self):\n        return 1\n",
    )
    .write("pkg/fmt.py", "X = 1\n")
    .write("pkg/use.py", USE)
    .write("pkg/calls.py", CALLS);
    p
}

fn report(path: &str, line: u64, caller: &str, verb: &str, named: &str) -> Report {
    (
        path.to_owned(),
        line,
        "MUT204".to_owned(),
        format!("`{caller}` {verb} `{named}` inside the forbidden callers of `root-name`"),
    )
}

#[test]
fn a_dotted_target_names_a_read_through_the_module_object() {
    let p = project("module_member_read", r#""pkg.Kind""#);
    let (reports, warnings) = run(&p);
    // The import of the name, from the root or from the defining module, and its uses are
    // judged at the class it resolves to, which the target does not name.
    assert_eq!(
        reports,
        vec![
            report("pkg/calls.py", 6, "through_alias", "reads", "pkg.Kind"),
            report("pkg/calls.py", 14, "constructed", "constructs", "pkg.Kind"),
            report("pkg/calls.py", 18, "handed", "hands on", "pkg.Kind"),
            report("pkg/use.py", 5, "through_root", "reads", "pkg.Kind"),
        ]
    );
    assert_eq!(warnings, Vec::<String>::new());
}

#[test]
fn a_glob_names_every_name_read_through_the_module_object() {
    let p = project("module_member_glob", r#""pkg.[Kfmh]*""#);
    let (reports, _) = run(&p);
    // A submodule read through its package is a module, not a name the package binds; the
    // package's own function is judged at its definition, as before.
    assert_eq!(
        reports,
        vec![
            report("pkg/calls.py", 6, "through_alias", "reads", "pkg.Kind"),
            report("pkg/calls.py", 10, "called", "calls", "pkg.make"),
            report("pkg/calls.py", 14, "constructed", "constructs", "pkg.Kind"),
            report("pkg/calls.py", 18, "handed", "hands on", "pkg.Kind"),
            report("pkg/use.py", 5, "through_root", "reads", "pkg.Kind"),
            report("pkg/use.py", 25, "own_definition", "calls", "pkg.helper"),
        ]
    );
}

#[test]
fn a_target_naming_a_definition_is_judged_at_the_definition() {
    // A target naming no name a module binds names the definition the access resolves to.
    let p = project(
        "module_member_dotted",
        r#""pkg.enums.make", "pkg.missing.Kind""#,
    );
    let (reports, warnings) = run(&p);
    assert_eq!(
        reports,
        vec![report(
            "pkg/calls.py",
            10,
            "called",
            "calls",
            "pkg.enums.make"
        )]
    );
    assert_eq!(
        warnings,
        vec![
            "error: `targets` entry `pkg.missing.Kind` of call-owners `root-name` (from pyproject.toml:9; contract at pyproject.toml:7) names no function, method, or class in the analyzed files"
                .to_owned(),
        ]
    );
}

#[test]
fn an_effect_boundary_judges_a_call_through_the_module_object() {
    let p = Project::new("module_member_boundary");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["EFF201"]

[[tool.heki.effect-boundaries]]
name = "no-root"
scopes = ["pkg.calls.called", "pkg.calls.through_alias"]
forbid-calls = ["pkg.make"]
"#,
    )
    .write("pkg/__init__.py", "from pkg.enums import make as make\n")
    .write("pkg/enums.py", "def make():\n    return 1\n")
    .write(
        "pkg/calls.py",
        CALLS
            .replace("from pkg.enums import Box\n", "")
            .split("\n\ndef constructed")
            .next()
            .unwrap(),
    );
    let (reports, _) = run(&p);
    assert_eq!(reports.len(), 1, "{reports:?}");
    let (path, line, code, message) = &reports[0];
    assert_eq!(
        (path.as_str(), *line, code.as_str()),
        ("pkg/calls.py", 9, "EFF201")
    );
    assert!(message.contains("`pkg.make`"), "{message}");
}

/// `pkg` binds `run` to `pkg.impl.act` and defines `top`. `pkg.runners`, a module below it,
/// binds `run_all` to the same function. `pkg.user` calls each through its module object.
fn last_segment_project(name: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\", \"EFF201\"]\n\n{contract}"),
    )
    .write(
        "pkg/__init__.py",
        "from pkg.impl import act as run\n\n\ndef top():\n    return 1\n",
    )
    .write("pkg/impl.py", "def act():\n    return 2\n")
    .write("pkg/runners.py", "from pkg.impl import act as run_all\n")
    .write(
        "pkg/user.py",
        "import pkg\nfrom pkg import runners\n\n\ndef through_root():\n    return pkg.run()\n\n\ndef below_root():\n    return runners.run_all()\n\n\ndef own_definition():\n    return pkg.top()\n",
    );
    p
}

#[test]
fn a_last_segment_glob_names_the_names_its_holder_binds() {
    // `?*` and `r*` in the last segment match the last name only, and `pkg` what holds it:
    // `pkg.run` and `pkg.top`, never `pkg.runners.run_all`, which a module below `pkg` binds.
    for (target, named) in [
        (
            "pkg.?*",
            &[
                (6, "through_root", "pkg.run"),
                (14, "own_definition", "pkg.top"),
            ][..],
        ),
        ("pkg.r*", &[(6, "through_root", "pkg.run")][..]),
    ] {
        let contract = format!(
            "[[tool.heki.call-owners]]\nname = \"root-name\"\ntargets = [\"{target}\"]\nforbidden-callers = [\"pkg.user\"]\n"
        );
        let p = last_segment_project("module_member_last_segment", &contract);
        let (reports, warnings) = run(&p);
        let expected: Vec<Report> = (named.iter())
            .map(|&(line, caller, called)| report("pkg/user.py", line, caller, "calls", called))
            .collect();
        assert_eq!(reports, expected, "{target}");
        assert_eq!(warnings, Vec::<String>::new(), "{target}");
    }
}

#[test]
fn an_effect_boundary_last_segment_glob_names_the_names_its_holder_binds() {
    let contract = "[[tool.heki.effect-boundaries]]\nname = \"no-root\"\nscopes = [\"pkg.user\"]\nforbid-calls = [\"pkg.?*\"]\n";
    let p = last_segment_project("module_member_last_segment_boundary", contract);
    let (reports, _) = run(&p);
    let lines: Vec<(&str, u64, &str)> = (reports.iter())
        .map(|(path, line, code, _)| (path.as_str(), *line, code.as_str()))
        .collect();
    assert_eq!(
        lines,
        [("pkg/user.py", 6, "EFF201"), ("pkg/user.py", 14, "EFF201")]
    );
}

#[test]
fn what_holds_a_last_segment_glob_is_anchored_at_its_top_level_module() {
    // The holder of a glob in the last segment is read as a literal name is: `pkg` names the
    // top-level package, never `vendor.pkg`, and `impl.C` is no part of `pkg.impl.C`, where
    // `C` and `pkg.impl.C` name the class.
    let p = Project::new("module_member_anchored_holder");
    p.write("pkg/__init__.py", "def top():\n    return 1\n")
        .write("pkg/impl.py", "class C:\n    def run(self):\n        return 2\n")
        .write("vendor/__init__.py", "")
        .write("vendor/pkg/__init__.py", "def top():\n    return 3\n")
        .write(
            "app.py",
            "import pkg\nimport vendor.pkg\nfrom pkg.impl import C\n\n\ndef own():\n    return pkg.top()\n\n\ndef vendored():\n    return vendor.pkg.top()\n\n\ndef method():\n    return C().run()\n",
        );
    let own = (7, "own", "pkg.top");
    let method = (15, "method", "pkg.impl.C.run");
    for (target, named) in [
        ("pkg.?*", &[own][..]),
        ("pkg.t*", &[own][..]),
        ("pkg.top", &[own][..]),
        ("C.r*", &[method][..]),
        ("pkg.impl.C.r*", &[method][..]),
        ("impl.C.r*", &[][..]),
    ] {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"root-name\"\ntargets = [\"{target}\"]\nforbidden-callers = [\"app\"]\n"),
        );
        let (reports, warnings) = run(&p);
        let expected: Vec<Report> = (named.iter())
            .map(|&(line, caller, called)| report("app.py", line, caller, "calls", called))
            .collect();
        assert_eq!(reports, expected, "{target}");
        let unmatched = named.is_empty().then(|| format!("error: `targets` entry `{target}` of call-owners `root-name` (from pyproject.toml:9; contract at pyproject.toml:7) names no function, method, or class in the analyzed files"));
        assert_eq!(warnings, Vec::from_iter(unmatched), "{target}");
    }
}

/// `pkg` and `pkg._api` take their names from `pkg.impl` with star imports, `pkg` through a
/// second one, and `pkg` lists none of them in its `__all__`.
fn starred(name: &str, target: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "heki.toml",
        &format!(
            "[lint]\nselect = [\"MUT204\"]\n\n[[call-owners]]\nname = \"root-name\"\ntargets = [\"{target}\"]\nforbidden-callers = [\"app\"]\n"
        ),
    )
    .write("pkg/__init__.py", "from pkg._api import *\n\n__all__ = []\n")
    .write("pkg/_api.py", "from pkg.impl import *\n")
    .write(
        "pkg/impl.py",
        "from time import sleep\n\n\ndef ship():\n    return 1\n\n\ndef shift():\n    return 2\n\n\ndef _pack():\n    return 3\n\n\ndef gone():\n    return 4\n\n\ndel gone\nLIMIT = 5\n",
    )
    .write(
        "app.py",
        "import pkg\nimport pkg._api\n\n\ndef run():\n    pkg.sleep(0)\n    return pkg.ship()\n\n\ndef inner():\n    return pkg._api.ship()\n",
    );
    p
}

/// How many definitions `heki inspect --contracts` counts for the one contract of `p`.
fn definitions(p: &Project) -> u64 {
    let (code, out, err) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    assert_eq!(code, 0, "{out}{err}");
    let inspected: Value = serde_json::from_str(&out).unwrap();
    (inspected["contracts"][0]["matched_definitions"].as_u64()).unwrap()
}

/// A target names the project function a star import binds, as the calls through the module
/// object read it: in a public module and a private one, also when the `__all__` of the module
/// leaves the name out. `heki inspect --contracts` counts that function.
#[test]
fn a_target_names_the_project_function_a_star_import_binds() {
    for (name, target, line, caller) in [
        ("module_member_star", "pkg.ship", 7, "run"),
        ("module_member_star_private", "pkg._api.ship", 11, "inner"),
    ] {
        let p = starred(name, target);
        let (reports, errors) = run(&p);
        assert_eq!(errors, Vec::<String>::new(), "{target}");
        assert_eq!(
            reports,
            [report("app.py", line, caller, "calls", target)],
            "{target}"
        );
        assert_eq!(definitions(&p), 1, "{target}");
    }
}

/// Not of the project's functions are a private name, which the star import leaves out, a name
/// its module deletes, a value, a name no module has, and a library function, whose calls have
/// the name the library gives it.
#[test]
fn a_target_a_star_import_binds_to_no_project_function_names_nothing() {
    for (name, target) in [
        ("module_member_star_left_out", "pkg._pack"),
        ("module_member_star_deleted", "pkg.gone"),
        ("module_member_star_value", "pkg.LIMIT"),
        ("module_member_star_missing", "pkg.shop"),
        ("module_member_star_library", "pkg.sleep"),
    ] {
        let p = starred(name, target);
        let (reports, errors) = run(&p);
        assert_eq!(reports, [], "{target}");
        assert_eq!(errors.len(), 1, "{target}: {errors:?}");
        assert!(
            errors[0].contains(&format!("`targets` entry `{target}`"))
                && errors[0].contains("names no function, method, or class"),
            "{errors:?}"
        );
        assert_eq!(definitions(&p), 0, "{target}");
    }
}
