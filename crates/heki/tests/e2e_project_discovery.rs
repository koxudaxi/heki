//! Project and module discovery end to end: source roots, which file owns a module name, the
//! target version, and how imports bind names (what `heki check` links across modules).

mod common;

use common::Project;
use serde_json::{Value, json};
use std::path::Path;

/// `import time` + a blocking helper.
const BLOCKING_WAIT: &str = "import time\n\n\ndef wait():\n    time.sleep(1)\n";

/// `heki check --output-format concise` of the project: `(exit code, stdout)`.
fn concise(p: &Project) -> (i32, String) {
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_ne!(code, 2, "{stderr}");
    (code, stdout)
}

/// `heki check` of the project in the full format, which shows each call chain.
fn full(p: &Project) -> String {
    let (code, stdout, stderr) = p.check(&[]);
    assert_ne!(code, 2, "{stderr}");
    stdout
}

#[test]
fn src_directories_are_source_roots_unless_they_are_packages() {
    // A namespace package under `src/` (no `__init__.py`): `acme.io` links.
    let p = Project::new("disc_src_namespace");
    p.write("src/acme/io.py", BLOCKING_WAIT).write(
        "src/acme/api.py",
        "from acme.io import wait\n\n\nasync def go():\n    wait()\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(stdout.contains("src/acme/api.py:5:5: EFF101 "), "{stdout}");
    let chain = full(&p);
    assert!(
        chain.contains("= related: src/acme/api.py:5:5: `go` calls `acme.io.wait`"),
        "{chain}"
    );

    // Modules directly under `src/` are top-level modules.
    let p = Project::new("disc_src_modules");
    p.write("src/helpers.py", BLOCKING_WAIT).write(
        "src/main.py",
        "from helpers import wait\n\n\nasync def go():\n    wait()\n",
    );
    assert!(concise(&p).1.contains("src/main.py:5:5: EFF101 "));

    // `src` is a package itself: its modules are `src.*`.
    let p = Project::new("disc_src_package");
    p.write("src/__init__.py", "")
        .write("src/helpers.py", BLOCKING_WAIT)
        .write(
            "src/main.py",
            "from src.helpers import wait\n\n\nasync def go():\n    wait()\n",
        );
    assert!(full(&p).contains("`go` calls `src.helpers.wait`"));
    p.write(
        "src/main.py",
        "from helpers import wait\n\n\nasync def go():\n    wait()\n",
    );
    assert_eq!(concise(&p), (0, String::new()));
}

/// `heki check --heuristic --fail-on warning --output-format concise <args>` run from `dir`, as
/// `Project::check` runs it: `(exit code, stdout)`.
fn concise_in(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = common::heki_command()
        .args([
            "check",
            "--heuristic",
            "--fail-on",
            "warning",
            "--output-format",
            "concise",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    let code = out.status.code().unwrap();
    assert_ne!(code, 2, "{stderr}");
    (code, String::from_utf8(out.stdout).unwrap())
}

/// A client created through a helper of another module, once per item (`EFF102` when the import
/// of the helper resolves).
const CLIENT_HELPER: &str = "import httpx\n\n\ndef client():\n    return httpx.Client()\n";

fn client_loop(module: &str) -> String {
    format!(
        "from {module} import client\n\n\ndef run(items):\n    for item in items:\n        client().get(item)\n"
    )
}

#[test]
fn a_project_without_configuration_is_rooted_where_heki_runs() {
    // Below the top of a Git working tree, the directory heki runs in is the root: `src/defs.py`
    // is `defs`, so the four statuses are a small constant and `OPT113` stays silent.
    let p = Project::new("disc_git_subdirectory");
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    common::init_repository(&p.dir);
    p.write(
        "tools/proj/src/defs.py",
        "STATUS_ORDER = [\"available\", \"caveated\", \"approximate\", \"unavailable\"]\n",
    )
    .write(
        "tools/proj/b_func.py",
        "from defs import STATUS_ORDER\n\n\ndef f(metrics):\n    return [m for s in STATUS_ORDER for m in metrics if m.status == s]\n",
    );
    let proj = p.dir.join("tools/proj");
    // `OPT113` is opt-in: the runs name it.
    let opt113 = ["--extend-select", "OPT113"];
    assert_eq!(concise_in(&proj, &opt113), (0, String::new()));
    // Run from the top, the top is the root: `tools/proj/src/defs.py` is `tools.proj.src.defs`.
    let (code, stdout) = concise_in(&p.dir, &[&opt113[..], &["tools/proj"]].concat());
    assert_eq!(code, 1);
    assert!(
        stdout.contains("tools/proj/b_func.py:5:57: OPT113 "),
        "{stdout}"
    );
    // So it is from a directory that does not hold the checked one.
    std::fs::create_dir_all(p.dir.join("tools/other")).unwrap();
    let (code, stdout) = concise_in(
        &p.dir.join("tools/other"),
        &[&opt113[..], &["../proj"]].concat(),
    );
    assert_eq!(code, 1);
    assert!(stdout.contains("proj/b_func.py:5:57: OPT113 "), "{stdout}");
    // A configuration file roots the project where it is, wherever heki runs.
    p.write("tools/proj/heki.toml", "");
    assert_eq!(
        concise_in(&p.dir, &[&opt113[..], &["tools/proj"]].concat()),
        (0, String::new())
    );

    // Outside a Git working tree too: `heki check pkg` names the modules `pkg.*`.
    let p = Project::new("disc_no_marker");
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    p.write("pkg/net.py", CLIENT_HELPER)
        .write("pkg/server.py", &client_loop("pkg.net"));
    let (code, stdout) = concise_in(&p.dir, &["pkg"]);
    assert_eq!(code, 1);
    assert!(stdout.contains("pkg/server.py:6:9: EFF102 "), "{stdout}");
    // Run inside the package, the package is the root: its modules are `net` and `server`.
    assert_eq!(concise_in(&p.dir.join("pkg"), &[]), (0, String::new()));
    // A checked directory that the current one does not hold is the root itself.
    let (code, stdout) = concise_in(&p.dir.join("pkg"), &[".."]);
    assert_eq!(code, 1);
    assert!(stdout.contains("server.py:6:9: EFF102 "), "{stdout}");
}

#[test]
fn src_lists_the_source_roots() {
    // A subdirectory application whose directories are namespace packages (`backend/config`).
    let p = Project::new("disc_src_subapp");
    p.write("backend/config/net.py", CLIENT_HELPER)
        .write("backend/server.py", &client_loop("config.net"));
    assert_eq!(concise(&p), (0, String::new()));
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"./backend/\"]\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(
        stdout.contains(&format!(
            "backend/server.py:6:9: EFF102 [warning] {} (through `config.net.client`)",
            "every iteration over parameter `items` allocates an unpooled client: `httpx.Client`"
        )),
        "{stdout}"
    );

    // A `lib/` layout: the package lives in `lib/pkg`.
    let p = Project::new("disc_src_lib");
    p.write("lib/pkg/__init__.py", "")
        .write("lib/pkg/net.py", CLIENT_HELPER)
        .write("lib/pkg/server.py", &client_loop("pkg.net"));
    assert_eq!(concise(&p), (0, String::new()));
    p.write("heki.toml", "src = [\"lib\"]\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(
        stdout.contains(&format!(
            "lib/pkg/server.py:6:9: EFF102 [warning] {} (through `pkg.net.client`)",
            "every iteration over parameter `items` allocates an unpooled client: `httpx.Client`"
        )),
        "{stdout}"
    );
}

#[test]
fn a_src_entry_naming_a_missing_path_is_warned_about_at_its_line() {
    // A misspelled entry removes the links between files, so it is named (exit code unchanged);
    // an entry that exists gives no warning.
    let p = Project::new("disc_src_missing");
    p.write("pkg/net.py", CLIENT_HELPER).write(
        "heki.toml",
        "src = [\n    \"scr\",\n    \".\",\n    \"lib\",\n]\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}");
    let warning = |entry: &str, line: u32| {
        format!(
            "warning: `src` entry `{entry}` (from heki.toml:{line}) names no path under the project root"
        )
    };
    assert!(stderr.contains(&warning("scr", 2)), "{stderr}");
    assert!(stderr.contains(&warning("lib", 4)), "{stderr}");
    assert!(!stderr.contains("`src` entry `.`"), "{stderr}");
    p.write("heki.toml", "src = [\".\"]\n");
    let (code, _, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 0);
    assert!(!stderr.contains("`src` entry"), "{stderr}");
}

#[test]
fn python_and_project_name_directories_are_detected_source_roots() {
    // A maturin layout (`python/acme`) and a directory named after the project holding the
    // package (`kit/kit`), as ty detects them; neither when it is a package.
    let p = Project::new("disc_detected_roots");
    p.write("pyproject.toml", "[project]\nname = \"kit\"\n")
        .write("python/acme/net.py", CLIENT_HELPER)
        .write("python/acme/server.py", &client_loop("acme.net"))
        .write("kit/kit/net.py", CLIENT_HELPER)
        .write("kit/kit/server.py", &client_loop("kit.net"));
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(
        stdout.contains("python/acme/server.py:6:9: EFF102 "),
        "{stdout}"
    );
    assert!(
        stdout.contains("kit/kit/server.py:6:9: EFF102 "),
        "{stdout}"
    );
    p.write("python/__init__.py", "")
        .write("kit/__init__.py", "");
    assert_eq!(concise(&p), (0, String::new()));
    std::fs::remove_file(p.dir.join("python/__init__.py")).unwrap();
    std::fs::remove_file(p.dir.join("kit/__init__.py")).unwrap();
    // Another project name names no source root, and `src` replaces the detected ones.
    p.write("pyproject.toml", "[project]\nname = \"other\"\n");
    let (_, stdout) = concise(&p);
    assert!(!stdout.contains("kit/kit/server.py"), "{stdout}");
    assert!(
        stdout.contains("python/acme/server.py:6:9: EFF102 "),
        "{stdout}"
    );
    p.write(
        "pyproject.toml",
        "[project]\nname = \"kit\"\n\n[tool.heki]\nsrc = [\"kit\"]\n",
    );
    let (_, stdout) = concise(&p);
    assert!(!stdout.contains("python/acme/server.py"), "{stdout}");
    assert!(
        stdout.contains("kit/kit/server.py:6:9: EFF102 "),
        "{stdout}"
    );
}

#[test]
fn src_entries_name_directories_inside_the_project() {
    let p = Project::new("disc_src_entries");
    p.write("a.py", "x = 1\n");
    for (entry, reason) in [
        ("../lib", "the directory is outside the project root"),
        ("/opt/lib", "the path must be relative to the project root"),
        (
            "packages/*",
            "globs are not accepted yet: list the directories",
        ),
    ] {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"{entry}\"]\n"),
        );
        let (code, _, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{entry}");
        assert!(
            stderr.contains(&format!(
                "error: pyproject.toml:5:8: invalid `src` entry `{entry}`: {reason}\n"
            )),
            "{stderr}"
        );
    }
}

/// A workspace below `p` whose root `pyproject.toml` holds `table`: `packages/core` in the src
/// layout with a blocking helper, `packages/api` in the flat layout calling it. Each also holds
/// a `main.py` and a `scripts` package of its own.
fn workspace<'p>(p: &'p Project, table: &str) -> &'p Project {
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"root\"\n\n{table}"),
    )
    .write(
        "packages/core/pyproject.toml",
        "[project]\nname = \"acme-core\"\n",
    )
    .write("packages/core/src/acme_core/__init__.py", "")
    .write("packages/core/src/acme_core/io.py", BLOCKING_WAIT)
    .write(
        "packages/api/pyproject.toml",
        "[project]\nname = \"acme-api\"\n",
    )
    .write("packages/api/acme_api/__init__.py", "")
    .write(
        "packages/api/acme_api/server.py",
        "from acme_core.io import wait\n\n\nasync def go():\n    wait()\n",
    )
}

/// The report of the call from `packages/api` into `packages/core`.
const CROSS_MEMBER: &str = "packages/api/acme_api/server.py:5:5: EFF101 ";

#[test]
fn touching_a_member_manifest_reports_the_whole_workspace() {
    let p = Project::new("disc_member_manifest");
    workspace(&p, "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n");
    p.write("tools/pyproject.toml", "[project]\nname = \"tools\"\n");
    let touched = |file: &str| {
        let (code, stdout, stderr) = p.check(&["--output-format", "concise", "--touched", file]);
        assert_ne!(code, 2, "{stderr}");
        (code, stdout)
    };
    // The manifest of a member decides which packages the calls of the others resolve to.
    for member in ["core", "api"] {
        let (code, stdout) = touched(&format!("packages/{member}/pyproject.toml"));
        assert_eq!(code, 1, "{member}: {stdout}");
        assert!(stdout.contains(CROSS_MEMBER), "{member}: {stdout}");
    }
    // A `pyproject.toml` of no member is passed over, as another TOML file is.
    assert_eq!(touched("tools/pyproject.toml"), (0, String::new()));
}

#[test]
fn uv_workspace_members_are_source_roots() {
    let p = Project::new("disc_uv_workspace");
    workspace(&p, "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n");
    // Several members hold a `main.py` and a `scripts` package: each keeps its name below the
    // project root, so `wait` and `scripts.helpers.wait` of one member are not the other's.
    for (member, helper) in [("api", BLOCKING_WAIT), ("cli", "def wait():\n    pass\n")] {
        p.write(
            &format!("packages/{member}/pyproject.toml"),
            "[project]\nname = \"x\"\n",
        )
        .write(
            &format!("packages/{member}/main.py"),
            &format!("{helper}\n\nasync def go():\n    wait()\n"),
        )
        .write(&format!("packages/{member}/scripts/__init__.py"), "")
        .write(&format!("packages/{member}/scripts/helpers.py"), helper)
        .write(
            &format!("packages/{member}/scripts/run.py"),
            "from .helpers import wait\nfrom scripts.helpers import wait as either\n\n\n\
                 async def go():\n    wait()\n    either()\n",
        );
    }
    let (_, stdout) = concise(&p);
    assert_eq!(
        stdout
            .lines()
            .filter(|l| l.contains(" EFF101 "))
            .collect::<Vec<_>>(),
        [
            "packages/api/acme_api/server.py:5:5: EFF101 [error] `acme_core.io.wait` always runs the \
             waiting call `time.sleep` on the event loop (1 call down, on every path)",
            "packages/api/main.py:9:5: EFF101 [error] `packages.api.main.wait` always runs the waiting \
             call `time.sleep` on the event loop (1 call down, on every path)",
            "packages/api/scripts/run.py:6:5: EFF101 [error] `packages.api.scripts.helpers.wait` always \
             runs the waiting call `time.sleep` on the event loop (1 call down, on every path)",
        ],
        "{stdout}"
    );
    assert!(
        full(&p).contains(
            "= related: packages/core/src/acme_core/io.py:5:5: `wait` calls `time.sleep`"
        ),
    );
    // A directory without a `pyproject.toml` is no member.
    std::fs::remove_file(p.dir.join("packages/core/pyproject.toml")).unwrap();
    assert!(!concise(&p).1.contains(CROSS_MEMBER));
}

#[test]
fn workspace_exclude_globs_drop_members() {
    let p = Project::new("disc_workspace_exclude");
    let table = |exclude: &str| {
        format!("[tool.uv.workspace]\nmembers = [\"packages/*\"]\nexclude = [{exclude}]\n")
    };
    workspace(&p, &table("\"./packages/co*/\""));
    assert!(!concise(&p).1.contains(CROSS_MEMBER));
    // An exclude glob's `*` spans path segments, as uv matches it.
    workspace(&p, &table("\"*/core\""));
    assert!(!concise(&p).1.contains(CROSS_MEMBER));
    workspace(&p, &table("\"packages/legacy\", \"[\""));
    assert!(concise(&p).1.contains(CROSS_MEMBER));
}

#[test]
fn hatch_and_pdm_workspace_members_are_source_roots() {
    let p = Project::new("disc_hatch_pdm_workspace");
    for table in [
        // Any Hatch environment's members, as paths or `{path = ...}` tables.
        "[tool.hatch.envs.test]\nworkspace.members = [\n  {path = \"packages/core\", features = [\"dev\"]},\n  \"packages/api\",\n]\n",
        "[tool.hatch.envs.default]\nworkspace.members = [\"packages/**\"]\nworkspace.exclude = [\"packages/legacy\"]\n",
        "[tool.pdm.workspace]\nmembers = [\"./packages/core/\", \"packages/a*\"]\n",
    ] {
        workspace(&p, table);
        assert!(concise(&p).1.contains(CROSS_MEMBER), "{table}");
    }
    // Members that name no directory below the project root, and a malformed glob.
    workspace(
        &p,
        "[tool.uv.workspace]\nmembers = [\"../core\", \"/packages/core\", \"packages/[\", \"packages/gone\", \"packages/api\"]\n",
    );
    assert!(!concise(&p).1.contains(CROSS_MEMBER));
    // `hatch.toml` holds Hatch's tables at its top level; a `heki.toml` reads the workspaces of
    // the `pyproject.toml` next to it.
    p.write(
        "hatch.toml",
        "[envs.default]\nworkspace.members = [\"packages/*\"]\n",
    );
    assert!(concise(&p).1.contains(CROSS_MEMBER));
    std::fs::remove_file(p.dir.join("hatch.toml")).unwrap();
    workspace(&p, "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n").write("heki.toml", "");
    assert!(concise(&p).1.contains(CROSS_MEMBER));
}

#[test]
fn the_src_setting_replaces_detected_workspace_members() {
    let p = Project::new("disc_workspace_src_setting");
    workspace(
        &p,
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n\n[tool.heki]\nsrc = [\"packages/api\"]\n",
    );
    assert!(!concise(&p).1.contains(CROSS_MEMBER));
    p.write(
        "pyproject.toml",
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n\n[tool.heki]\nsrc = [\"packages/api\", \"packages/core/src\"]\n",
    );
    assert!(concise(&p).1.contains(CROSS_MEMBER));
}

#[test]
fn a_package_owns_its_name_over_a_module_of_the_same_name() {
    let p = Project::new("disc_package_over_module");
    p.write("pkg/__init__.py", BLOCKING_WAIT)
        .write("pkg.py", "def wait():\n    pass\n")
        .write(
            "app.py",
            "from pkg import wait\n\n\nasync def go():\n    wait()\n",
        );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(stdout.contains("app.py:5:5: EFF101 "), "{stdout}");
    // The other way round: the package's no-op wins over the module's blocking `wait`.
    p.write("pkg/__init__.py", "def wait():\n    pass\n")
        .write("pkg.py", BLOCKING_WAIT);
    assert_eq!(concise(&p), (0, String::new()));
    // A stub package still loses to the module implementation.
    std::fs::remove_file(p.dir.join("pkg/__init__.py")).unwrap();
    p.write("pkg/__init__.pyi", "def wait() -> None: ...\n");
    assert!(concise(&p).1.contains("app.py:5:5: EFF101 "));
}

#[test]
fn a_typing_stub_importing_builtins_patches_nothing() {
    let p = Project::new("disc_stub_builtins");
    p.write(
        "a.py",
        "def build(items):\n    xs = list()\n    for item in items:\n        xs = xs + [item]\n    return xs\n",
    )
    .write("m.pyi", "import builtins\n\n\ndef f(x: builtins.str) -> None: ...\n");
    let concise = || {
        p.check(&["--output-format", "concise", "--extend-select", "OPT101"])
            .1
    };
    assert!(concise().contains("a.py:4:9: OPT101 "));
    // The same import in a module that runs may rebind `list`.
    p.write("m.py", "import builtins\n");
    assert!(!concise().contains("OPT101"));
}

/// The rewrite of a list built by the name `list`, and whether `--diff` shows it and `--fix`
/// writes it.
struct ListRewrite {
    p: Project,
}

const BUILT_BY_NAME: &str = "def build(items):\n    xs = list()\n    for item in items:\n        xs = xs + [item]\n    return xs\n";

impl ListRewrite {
    fn new(name: &str) -> Self {
        let p = Project::new(name);
        p.write("a.py", BUILT_BY_NAME);
        Self { p }
    }

    fn is_applied(&self) -> bool {
        let run = |mode: &str| self.p.check(&["--extend-select", "OPT101", mode]);
        let (_, diff, _) = run("--diff");
        assert_eq!(self.p.read("a.py"), BUILT_BY_NAME);
        let (_, _, stderr) = run("--fix");
        let applied = self.p.read("a.py") != BUILT_BY_NAME;
        assert_eq!(
            diff.contains("+        xs.append(item)\n"),
            applied,
            "{diff}{stderr}"
        );
        self.p.write("a.py", BUILT_BY_NAME);
        applied
    }
}

/// Python runs a file in an encoding heki does not read, so the file may rebind `list`. It
/// refuses bytes that are no text in their encoding, and never runs a stub.
#[test]
fn a_file_in_an_encoding_heki_does_not_read_may_patch_builtins() {
    let rewrite = ListRewrite::new("disc_unread_encoding_builtins");
    assert!(rewrite.is_applied());
    let legacy: &[u8] = b"# coding: cp1252\nimport builtins\n\nbuiltins.list = tuple\n";
    let no_text: &[u8] = b"import builtins\n\nbuiltins.list = tuple\nx = '\xff'\n";
    for (name, bytes, applied) in [
        ("m.py", legacy, false),
        ("m.pyi", legacy, true),
        ("m.py", no_text, true),
    ] {
        let path = rewrite.p.dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(rewrite.is_applied(), applied, "{name}");
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_file_heki_may_not_open_may_patch_builtins() {
    use std::os::unix::fs::PermissionsExt as _;
    let rewrite = ListRewrite::new("disc_locked_builtins");
    rewrite
        .p
        .write("m.py", "import builtins\n\nbuiltins.list = tuple\n");
    let locked = rewrite.p.dir.join("m.py");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let applied = rewrite.is_applied();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!applied);
}

#[test]
fn a_file_that_does_not_parse_is_reported_and_the_others_are_checked() {
    // A Python 2 file cannot run, so nothing it would do is assumed: the other files are checked
    // as usual, its `builtins` patch blocks no fix, and it is a report of its own, as is a file
    // that is not UTF-8 (Python takes both for syntax errors).
    let p = Project::new("disc_syntax_error_file");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/api.py",
            "import time\n\n\nasync def go():\n    time.sleep(1)\n",
        )
        .write(
            "pkg/build.py",
            "def build(items):\n    xs = []\n    for item in items:\n        xs = xs + [item]\n    return xs\n",
        )
        .write(
            "pkg/py2.py",
            "import builtins\nbuiltins.list = tuple\nprint \"done\"\n",
        );
    std::fs::write(p.dir.join("pkg/bytes.py"), b"x = '\xff'\n").unwrap();
    let check = |args: &[&str]| p.check(&[&["--extend-select", "OPT101"][..], args].concat());
    let (code, stdout, stderr) = check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.contains("pkg/api.py:5:5: EFF101 "), "{stdout}");
    assert!(stdout.contains("pkg/build.py:4:9: OPT101 "), "{stdout}");
    assert!(
        stdout.contains("pkg/py2.py:3:7: invalid-syntax [error] syntax error: "),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "pkg/bytes.py:1:1: invalid-syntax [error] the file is not text in its encoding: stream did not contain valid UTF-8"
        ),
        "{stdout}"
    );
    // JSON and SARIF hold them among the diagnostics; the run executed successfully.
    let (_, stdout, _) = check(&["--output-format", "json"]);
    let diags: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(diags.as_array().map(Vec::len), Some(4), "{stdout}");
    let (code, stdout, _) = check(&["--output-format", "sarif"]);
    assert_eq!(code, 1);
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    let run = &sarif["runs"][0];
    assert_eq!(run["results"].as_array().map(Vec::len), Some(4), "{stdout}");
    assert_eq!(
        run["invocations"][0]["executionSuccessful"], true,
        "{stdout}"
    );
    let syntax = (run["results"].as_array().unwrap().iter())
        .find(|r| {
            r["ruleId"] == "invalid-syntax"
                && r["message"]["text"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("syntax error: "))
        })
        .unwrap();
    let place = &syntax["locations"][0]["physicalLocation"];
    assert_eq!(place["artifactLocation"]["uri"], "pkg/py2.py");
    assert_eq!(place["region"]["startLine"], 3, "{place}");
    let (code, _, stderr) = check(&["--fix"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(p.read("pkg/build.py").contains("xs.append(item)"));
    // Once every file reads and parses, the run executes successfully.
    p.write("pkg/py2.py", "print(\"done\")\n")
        .write("pkg/bytes.py", "x = 1\n");
    let (code, stdout, _) = check(&["--output-format", "sarif"]);
    assert_eq!(code, 1);
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(
        sarif["runs"][0]["invocations"][0],
        json!({ "executionSuccessful": true, "toolExecutionNotifications": [] })
    );
}

#[test]
fn a_module_that_does_not_parse_leaves_the_names_under_it_unresolved() {
    // A project module owns its name over a module the catalog lists, also when it does not
    // parse: then the names under it are unknown, never the catalog's.
    let p = Project::new("disc_unread_module");
    p.write(
        "api.py",
        "import requests\n\n\nclass Client(requests.Session):\n    pass\n\n\nasync def fetch(url):\n    return requests.get(url)\n\n\nasync def open_session(url):\n    return requests.Session().get(url)\n\n\nasync def derived(url):\n    return Client().get(url)\n",
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    for line in [9, 13, 17] {
        assert!(
            stdout.contains(&format!("api.py:{line}:12: EFF101 ")),
            "{stdout}"
        );
    }
    p.write("requests.py", "def get(url):\n    return url\n");
    assert!(!concise(&p).1.contains("api.py:9:12: "));
    p.write(
        "requests.py",
        "def get(url):\n    return url\nprint \"done\"\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(
        (code, stdout.as_str()),
        (
            1,
            "requests.py:3:7: invalid-syntax [error] syntax error: Simple statements must be separated by newlines or semicolons (1 error(s))\n"
        ),
        "{stderr}"
    );
    // A name imported from a project module that does not parse resolves to nothing either.
    std::fs::remove_file(p.dir.join("requests.py")).unwrap();
    std::fs::remove_file(p.dir.join("api.py")).unwrap();
    let net = "import httpx\n\n\ndef pull(url):\n    return httpx.get(url)\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/net.py", net)
        .write(
            "pkg/use.py",
            "from pkg.net import pull\n\n\nasync def go(url):\n    return pull(url)\n",
        );
    assert!(concise(&p).1.contains("pkg/use.py:5:12: EFF101 "));
    p.write("pkg/net.py", &format!("{net}print \"done\"\n"));
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(!stdout.contains("EFF101"), "{stdout}");
    // So is a class of it that an annotation names: iterating its instance runs no query.
    std::fs::remove_dir_all(p.dir.join("pkg")).unwrap();
    p.write(
        "rows.py",
        "import sqlalchemy.orm\n\n\nasync def rows(q: sqlalchemy.orm.Query):\n    for row in q:\n        pass\n",
    );
    assert!(
        concise(&p)
            .1
            .contains("rows.py:5:16: EFF101 [warning, heuristic] ")
    );
    p.write("sqlalchemy/orm.py", "print \"done\"\n");
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(!stdout.contains("EFF101"), "{stdout}");
}

#[test]
fn syntax_newer_than_the_target_version_is_analyzed_not_reported() {
    // Reporting syntax the target cannot run is Ruff's single-file check; heki analyzes the
    // file with the newest grammar and the target's semantics.
    let p = Project::new("disc_target_syntax");
    p.write(
        "templates.py",
        "import time\n\n\nasync def render(name):\n    time.sleep(1)\n    return t\"hello {name}\"\n",
    );
    let (code, stdout, stderr) =
        p.check(&["--target-version", "py311", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.contains("templates.py:5:5: EFF101 "), "{stdout}");
    assert!(!stderr.contains("syntax error"), "{stderr}");
}

#[test]
fn requires_python_exclusions_move_the_target_version() {
    let p = Project::new("disc_requires_python");
    p.write(
        "comps.py",
        "import requests\n\n\nasync def fetch_all(urls):\n    return [requests.get(u) for u in urls]\n",
    );
    // Python 3.11 runs the comprehension in a frame of its own (`<listcomp>` in the report);
    // 3.12+ inlines it (PEP 709).
    let runs_as_py311 = |spec: &str| {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\nrequires-python = \"{spec}\"\n"),
        );
        let (code, stdout, stderr) = p.check(&["--select", "EFF101"]);
        assert_eq!(code, 1, "{spec}: {stderr}");
        stdout.contains("<listcomp>")
    };
    assert!(runs_as_py311(">=3.11"));
    assert!(!runs_as_py311(">=3.11, !=3.11.*"));
    assert!(runs_as_py311("<3.12"));
    assert!(runs_as_py311(">=3.9, <3.11"));
}

#[test]
fn a_function_local_class_does_not_merge_with_a_module_class_of_its_name() {
    let p = Project::new("disc_local_class");
    p.write(
        "a.py",
        "import time\n\n\nclass Worker:\n    def run(self):\n        pass\n\n\ndef factory():\n    class Worker:\n        def run(self):\n            time.sleep(1)\n\n    return Worker\n\n\nasync def go():\n    Worker().run()\n",
    );
    assert_eq!(concise(&p), (0, String::new()));
    let (_, stdout, _) = p.heki(&["dump-ir", "a.py"]);
    assert!(
        stdout.contains("\"factory.<locals>.Worker.run\""),
        "{stdout}"
    );
}

#[test]
fn an_alias_spelling_the_first_component_binds_the_submodule() {
    let p = Project::new("disc_dotted_alias");
    p.write("pkg/__init__.py", "def wait():\n    pass\n")
        .write("pkg/io.py", BLOCKING_WAIT)
        .write(
            "app.py",
            "import pkg.io as pkg\n\n\nasync def go():\n    pkg.wait()\n",
        );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(stdout.contains("app.py:5:5: EFF101 "), "{stdout}");
    let chain = full(&p);
    assert!(
        chain.contains("= related: app.py:5:5: `go` calls `pkg.io.wait`"),
        "{chain}"
    );
    // Without the alias `import pkg.io` binds `pkg`: its no-op `wait`.
    p.write(
        "app.py",
        "import pkg.io\n\n\nasync def go():\n    pkg.wait()\n",
    );
    assert_eq!(concise(&p), (0, String::new()));
}

/// Only what is `typing.TYPE_CHECKING` at run time guards type-only imports, on every clause
/// of an `if` statement.
#[test]
fn type_checking_guards_resolve_to_the_typing_flag_on_every_clause() {
    let p = Project::new("disc_type_checking");
    let blocking_pause = "\n\nasync def go():\n    pause(1)\n";
    // A class attribute that is true at run time: the import runs.
    p.write(
        "flags.py",
        &format!("class Flags:\n    TYPE_CHECKING = True\n\n\nif Flags.TYPE_CHECKING:\n    from time import sleep as pause\n{blocking_pause}"),
    )
    // `elif typing.TYPE_CHECKING:` never runs: the `else` binds `pause`.
    .write(
        "elif_guard.py",
        &format!("import sys\nimport typing\n\nif sys.version_info >= (9, 0):\n    pass\nelif typing.TYPE_CHECKING:\n    from time import sleep as pause\nelse:\n    def pause(n):\n        pass\n{blocking_pause}"),
    )
    // `else` of `not TYPE_CHECKING` is the type-only clause.
    .write(
        "negated.py",
        &format!("from typing import TYPE_CHECKING as TC\n\nif not TC:\n    def pause(n):\n        pass\nelse:\n    from time import sleep as pause\n{blocking_pause}"),
    )
    // The `TYPE_CHECKING = False` fallback is a guard too.
    .write(
        "fallback.py",
        &format!("try:\n    from typing import TYPE_CHECKING\nexcept ImportError:\n    TYPE_CHECKING = False\n\nif TYPE_CHECKING:\n    from time import sleep as pause\nelse:\n    def pause(n):\n        pass\n{blocking_pause}"),
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    let reported: Vec<&str> = stdout
        .lines()
        .map(|l| l.split(':').next().unwrap())
        .collect();
    assert_eq!(reported, ["flags.py"], "{stdout}");
}

#[test]
fn a_later_definition_replaces_an_imported_name() {
    let p = Project::new("disc_import_then_def");
    let call = "\n\nasync def go():\n    sleep(1)\n";
    // The local no-op replaces the import before any call can run.
    p.write(
        "replaced.py",
        &format!("from time import sleep\n\n\ndef sleep(n):\n    pass\n{call}"),
    )
    // A conditional fallback, or a definition before the import, does not.
    .write(
        "fallback.py",
        &format!(
            "from time import sleep\n\nif not sleep:\n    def sleep(n):\n        pass\n{call}"
        ),
    )
    .write(
        "imported_last.py",
        &format!("def sleep(n):\n    pass\n\n\nfrom time import sleep\n{call}"),
    );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    let reported: Vec<&str> = stdout
        .lines()
        .map(|l| l.split(':').next().unwrap())
        .collect();
    assert_eq!(reported, ["fallback.py", "imported_last.py"], "{stdout}");
}

#[test]
fn a_relative_import_past_the_top_level_package_binds_nothing() {
    let p = Project::new("disc_relative_beyond");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/mod.py",
            "def helper():\n    try:\n        from ..time import sleep\n    except ImportError:\n        return\n    sleep(1)\n\n\nasync def go():\n    helper()\n",
        )
        .write(
            "pkg/sub/__init__.py",
            "",
        )
        .write(
            "pkg/sub/inner.py",
            "from ..blocking import wait\n\n\nasync def go():\n    wait()\n",
        )
        .write("pkg/blocking.py", BLOCKING_WAIT);
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    // `from ..blocking` in `pkg.sub.inner` is `pkg.blocking`; `..time` in `pkg.mod` raises.
    assert!(stdout.contains("pkg/sub/inner.py:5:5: EFF101 "), "{stdout}");
    assert!(!stdout.contains("pkg/mod.py"), "{stdout}");
}

// Unix only: the directory is made unreadable with permission bits; on Windows that takes an
// access control list, which std cannot set.
#[cfg(unix)]
#[test]
fn an_excluded_directory_is_never_entered() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new("disc_excluded_unreadable");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nextend-exclude = [\"generated\"]\n",
    )
    .write(
        "a.py",
        "import time\n\n\nasync def go():\n    time.sleep(1)\n",
    )
    .write("generated/g.py", "x = 1\n");
    let generated = p.dir.join("generated");
    std::fs::set_permissions(&generated, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = concise(&p);
    std::fs::set_permissions(&generated, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, stdout) = result;
    assert_eq!(code, 1);
    assert!(stdout.contains("a.py:5:5: EFF101 "), "{stdout}");
}

#[test]
fn relative_imports_may_climb_to_a_project_root_that_is_a_package() {
    let p = Project::new("disc_root_package_relative");
    p.write("__init__.py", "")
        .write("blocking.py", BLOCKING_WAIT)
        .write("pkg/__init__.py", "")
        .write(
            "pkg/mod.py",
            "from ..blocking import wait\n\n\nasync def go():\n    wait()\n",
        );
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1);
    assert!(stdout.contains("pkg/mod.py:5:5: EFF101 "), "{stdout}");
    // Without the root package the same import climbs past `pkg`.
    std::fs::remove_file(p.dir.join("__init__.py")).unwrap();
    assert_eq!(concise(&p), (0, String::new()));
}

/// The reports of the rule `code` by `heki check` with `args`, as `path:line`.
fn tools_reports(p: &Project, args: &[&str], code: &str) -> Vec<String> {
    let args = [args, &["--extend-select", code]].concat();
    let (_, stdout) = concise_in(&p.dir, &args);
    (stdout.lines())
        .filter(|l| l.contains(&format!(": {code} ")))
        .map(|l| l.split(':').take(2).collect::<Vec<_>>().join(":"))
        .collect()
}

/// A package `tools` with its own `heki.toml`, whose modules `a` and `b` import each other: `a`
/// relatively, `b` as `import` says.
fn cycle_in_tools(name: &str, import: &str) -> Project {
    let p = Project::new(name);
    p.write("tools/__init__.py", "")
        .write("tools/heki.toml", "")
        .write(
            "tools/a.py",
            "from .b import g\n\n\ndef f():\n    return g\n",
        )
        .write(
            "tools/b.py",
            &format!("{import}\n\n\ndef g():\n    return 1\n"),
        );
    p
}

#[test]
fn an_import_by_the_own_name_of_a_root_that_is_a_package_is_an_edge_to_its_module() {
    let cycle = ["tools/b.py:1"];
    for import in [
        "from tools.a import f",
        "from tools import a",
        "import tools.a as a",
        "import tools.a",
        "from tools.a import *",
        "from .a import f",
        "from . import a",
    ] {
        let p = cycle_in_tools("disc_root_package_edge", import);
        for args in [&["tools"][..], &["."]] {
            assert_eq!(
                tools_reports(&p, args, "IMP101"),
                cycle,
                "{import} {args:?}"
            );
        }
    }
    // The bare name a script run from the directory uses.
    let p = cycle_in_tools("disc_root_package_bare_edge", "from a import f");
    assert_eq!(tools_reports(&p, &["tools"], "IMP101"), cycle);
    // A name the package has no module for is no edge.
    for import in [
        "import tools",
        "from tools import missing",
        "import tools.missing",
    ] {
        let p = cycle_in_tools("disc_root_package_no_edge", import);
        assert!(
            tools_reports(&p, &["tools"], "IMP101").is_empty(),
            "{import}"
        );
    }
    // An import contract names the module as heki does, relative to the root.
    let p = cycle_in_tools("disc_root_package_contract", "from tools.a import f");
    p.write(
        "tools/heki.toml",
        "[[import-boundaries]]\nname = \"b\"\nimporters = [\"b\"]\nforbid-imports = [\"a\"]\n",
    );
    assert_eq!(tools_reports(&p, &["tools"], "IMP201"), ["tools/b.py:1"]);
}

/// The name of a package holds the packages above it, up to the first directory that is none:
/// `app.tools` for `lib/app/tools/`.
#[test]
fn a_root_below_another_package_has_its_dotted_name() {
    for (import, named) in [
        ("from app.tools.a import f", true),
        ("from tools.a import f", false),
        ("from app.a import f", false),
        ("from lib.app.tools.a import f", false),
    ] {
        let p = Project::new("disc_root_package_nested");
        p.write("lib/app/__init__.py", "")
            .write("lib/app/tools/__init__.py", "")
            .write("lib/app/tools/heki.toml", "")
            .write("lib/app/tools/a.py", "from .b import g\n\nf = g\n")
            .write("lib/app/tools/b.py", &format!("{import}\n\ng = 1\n"));
        assert_eq!(
            !tools_reports(&p, &["lib/app/tools"], "IMP101").is_empty(),
            named,
            "{import}"
        );
    }
}

/// An import that goes on with no module of the root names what it named before: a library of the
/// root's name. So does one of a root named like a standard-library module, which Python finds
/// first. A module of the root named like it takes the name.
#[test]
fn the_own_name_of_a_root_gives_way_to_a_library_and_to_a_module_of_that_name() {
    let p = Project::new("disc_root_package_library");
    p.write("requests/__init__.py", "")
        .write("requests/heki.toml", "")
        .write(
            "requests/app.py",
            "import requests\nfrom requests import get\n\n\nasync def go(url):\n    get(url)\n    requests.get(url)\n",
        );
    assert_eq!(
        tools_reports(&p, &["requests"], "EFF101"),
        ["requests/app.py:6", "requests/app.py:7"]
    );

    let p = Project::new("disc_root_package_stdlib");
    p.write("time/__init__.py", "")
        .write("time/heki.toml", "")
        .write(
            "time/sleep.py",
            "from time import sleep\n\n\nasync def pause():\n    sleep(1)\n",
        );
    assert_eq!(tools_reports(&p, &["time"], "EFF101"), ["time/sleep.py:5"]);

    let p = cycle_in_tools(
        "disc_root_package_module_of_its_name",
        "from tools.a import f",
    );
    p.write("tools/tools/__init__.py", "")
        .write("tools/tools/a.py", "def f():\n    pass\n");
    assert!(tools_reports(&p, &["tools"], "IMP101").is_empty());
}

/// heki follows no call through an import by the root's own name: a store through any of the ways
/// to name the module (`import tools.slow`, `sys.modules["tools.slow"]`) may replace what the call
/// runs, and heki does not follow them all. A relative import is followed, as before.
#[test]
fn calls_through_the_own_name_of_a_root_are_not_followed() {
    let reader = |import: &str, from: &str| {
        format!(
            "{import}\n{from}\n\n\nasync def function():\n    slow.wait()\n\n\nasync def method():\n    Client().get()\n"
        )
    };
    let project = |reader: &str, patches: &str| {
        let p = Project::new("disc_root_package_calls");
        p.write("tools/__init__.py", "")
            .write("tools/heki.toml", "")
            .write(
                "tools/slow.py",
                "import time\n\n\ndef wait():\n    time.sleep(1)\n\n\nclass Client:\n    def get(self):\n        time.sleep(1)\n\n\nclass Quiet:\n    def get(self):\n        pass\n\n\ndef quiet(*args):\n    return Quiet()\n",
            )
            .write("tools/reader.py", reader)
            .write("tools/patches.py", patches);
        tools_reports(&p, &["tools"], "EFF101")
    };
    let own = reader("from tools import slow", "from tools.slow import Client");
    for patches in [
        "",
        "import tools.slow\n\ntools.slow.wait = tools.slow.quiet\n",
        "import tools.slow\n\ntools.slow.Client.get = tools.slow.quiet\n",
        "import tools.slow\n\ntools.slow.Client = tools.slow.Quiet\n",
        "import tools.slow\n\ntools.slow.Client.__new__ = tools.slow.quiet\n",
        "import tools.slow\n\nsetattr(tools.slow, \"wait\", tools.slow.quiet)\n",
        "import tools.slow\n\n\ndef patch(module):\n    module.wait = module.quiet\n\n\npatch(tools.slow)\n",
        "import importlib\n\nslow = importlib.import_module(\"tools.slow\")\nslow.wait = slow.quiet\n",
        "import sys\n\nfrom . import slow as _\n\nslow = sys.modules[\"tools.slow\"]\nslow.wait = slow.quiet\n",
        "def patch():\n    from tools import slow\n\n    slow.wait = slow.quiet\n\n\npatch()\n",
    ] {
        let reports = project(&own, patches);
        assert!(reports.is_empty(), "{patches}: {reports:?}");
    }
    let relative = reader("from . import slow", "from .slow import Client");
    assert_eq!(
        project(&relative, ""),
        ["tools/reader.py:6", "tools/reader.py:10"]
    );
}

/// A store by the root's own name, in each way Python has to name the object, may replace what a
/// call runs: the call is no exact report. One of another class stays exact, and so does every
/// call when the module only reads by the own name.
#[test]
fn a_store_by_the_own_name_of_a_root_lowers_the_calls_it_may_replace() {
    let slow = "import time\n\n\ndef wait():\n    time.sleep(1)\n\n\nclass Client:\n    def get(self):\n        time.sleep(1)\n\n\nclass Other:\n    def send(self):\n        time.sleep(1)\n\n\nclass Quiet:\n    def get(self):\n        pass\n\n\ndef quiet(*args):\n    return Quiet()\n";
    let reader = "from . import slow\nfrom .slow import Client, Other\n\n\nasync def function():\n    slow.wait()\n\n\nasync def method():\n    Client().get()\n\n\nasync def other():\n    Other().send()\n";
    // The lines of the calls, with `e` for an exact report and `h` for a heuristic one.
    let calls = |init: &str, patches: &str| {
        let p = Project::new("disc_root_package_stores");
        p.write("tools/__init__.py", init)
            .write("tools/heki.toml", "")
            .write("tools/slow.py", slow)
            .write("tools/reader.py", reader)
            .write("tools/patches.py", patches);
        let (_, stdout) = concise_in(&p.dir, &["tools"]);
        (stdout.lines())
            .filter(|l| l.starts_with("tools/reader.py:") && l.contains(": EFF101 "))
            .map(|l| {
                let exact = if l.contains("heuristic") { 'h' } else { 'e' };
                format!("{}{exact}", l.split(':').nth(1).unwrap())
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (kept, function, method, both) = ("6e 10e 14e", "6h 10e 14e", "6e 10h 14e", "6h 10h 14e");
    for (patches, expected) in [
        (
            "import tools.slow\n\nclient = tools.slow.Client()\nclient.get()\n",
            kept,
        ),
        (
            "from tools.slow import Client, wait\n\nrun = wait\n\n\ndef use(client: Client):\n    client.get()\n    run()\n",
            kept,
        ),
        (
            "import tools.slow\n\ntools.slow.wait = tools.slow.quiet\n",
            function,
        ),
        (
            "from tools import slow\n\nslow.wait = slow.quiet\n",
            function,
        ),
        ("import tools.slow as m\n\nm.wait = m.quiet\n", function),
        (
            "import importlib\n\nm = importlib.import_module(\"tools.slow\")\nm.wait = m.quiet\n",
            function,
        ),
        (
            "import tools.slow\n\nsetattr(tools.slow, \"wait\", tools.slow.quiet)\n",
            function,
        ),
        (
            "from unittest import mock\n\nmock.patch(\"tools.slow.wait\").start()\n",
            function,
        ),
        (
            "import tools.slow\n\ntools.slow.Client.get = tools.slow.quiet\n",
            method,
        ),
        (
            "from tools.slow import Client, quiet\n\nsetattr(Client, \"get\", quiet)\n",
            method,
        ),
        (
            "import tools.slow\n\ntools.slow.Client.__new__ = tools.slow.quiet\n",
            method,
        ),
        (
            "from tools.slow import Client, quiet\n\nClient.__new__ = quiet\n",
            method,
        ),
        (
            "def patch():\n    import tools.slow\n\n    tools.slow.wait = tools.slow.quiet\n    tools.slow.Client.get = tools.slow.quiet\n\n\npatch()\n",
            both,
        ),
        (
            "import tools.slow\n\n\nclass Registry:\n    @classmethod\n    def install(cls):\n        cls.done = True\n        tools.slow.wait = tools.slow.quiet\n\n\nRegistry.install()\n",
            function,
        ),
    ] {
        assert_eq!(calls("", patches), expected, "{patches}");
    }
    // Through a parameter, the store binds on the class handed over.
    let helper = "from tools.slow import Client, quiet\n\n\ndef patch(cls):\n    cls.get = quiet\n\n\npatch(Client)\n";
    assert_eq!(calls("", helper), method);
    // What the package's own file binds is what its name gives.
    for (init, patches, expected) in [
        (
            "from .slow import Client\n",
            "from tools import Client, slow\n\nClient.get = slow.quiet\n",
            method,
        ),
        (
            "from . import slow\n",
            "from tools import slow\n\nslow.wait = slow.quiet\n",
            function,
        ),
        (
            "from .slow import *\n",
            "import tools.slow\n\ntools.wait = 1\ntools.slow.wait = tools.slow.quiet\n",
            function,
        ),
    ] {
        assert_eq!(calls(init, patches), expected, "{init}{patches}");
    }
    // One of two classes, and one handed as a class: both may be the receiver.
    for patches in [
        "import sys\n\nfrom tools.slow import Client, Quiet, quiet\n\ncls = Client if sys.argv else Quiet\ncls.__new__ = quiet\n",
        "from tools.slow import Client, quiet\n\n\ndef install(cls: type[Client]):\n    cls.__new__ = quiet\n\n\ninstall(Client)\n",
    ] {
        assert!(calls("", patches).contains("10h"), "{patches}");
    }
}

/// `from tools import cache` takes what the root's `__init__.py` binds to the name, and the module
/// `cache` when the file binds nothing to it.
#[test]
fn a_name_the_root_package_binds_is_not_its_module() {
    for (init, module) in [
        ("from .b import g as a\n", false),
        ("from .b import *\n", false),
        ("a = {}\nfrom . import a\n", false),
        ("def f():\n    global a\n    a = {}\nf()\n", false),
        ("def f(\n", false),
        ("from .b import g\n", true),
    ] {
        let p = cycle_in_tools("disc_root_package_bound_name", "from tools import a");
        p.write("tools/__init__.py", init);
        let reports = tools_reports(&p, &["tools"], "IMP101");
        assert_eq!(!reports.is_empty(), module, "{init}: {reports:?}");
    }
}

/// The warnings of a run on configurations it does not read.
fn unread(p: &Project, args: &[&str]) -> Vec<String> {
    let (code, _, stderr) = p.heki(args);
    assert_ne!(code, 2, "{stderr}");
    (stderr.lines())
        .filter(|l| l.contains("heki reads"))
        .map(str::to_owned)
        .collect()
}

/// heki reads the first configuration of the project root. Another one there, which it does not
/// read, is a warning in every format and command that loads the project, and changes no exit
/// code.
#[test]
fn two_configurations_warn() {
    let table = "[tool.heki.lint]\nselect = [\"MUT101\"]\n";
    let end = "is applied or checked. Keep one of them, or name the file with `--config`";
    for (files, text) in [
        (
            [("heki.toml", ""), ("pyproject.toml", table)].as_slice(),
            "`heki.toml` and not the `[tool.heki]` table of `pyproject.toml` beside it: nothing in that table",
        ),
        (
            &[(".heki.toml", ""), ("pyproject.toml", table)],
            "`.heki.toml` and not the `[tool.heki]` table of `pyproject.toml` beside it: nothing in that table",
        ),
        (
            &[("heki.toml", ""), (".heki.toml", "")],
            "`heki.toml` and not `.heki.toml` beside it: nothing in that file",
        ),
        (
            &[
                ("heki.toml", ""),
                (".heki.toml", ""),
                ("pyproject.toml", table),
            ],
            "`heki.toml` and not `.heki.toml` or the `[tool.heki]` table of `pyproject.toml` beside it: nothing in them",
        ),
    ] {
        let p = Project::new("disc_two_configurations");
        p.write("app.py", "x = 1\n");
        for (file, text) in files {
            p.write(file, text);
        }
        let expected = [format!("warning: heki reads {text} {end}")];
        for args in [
            ["check"].as_slice(),
            &["check", "--output-format", "json"],
            &["check", "--fix"],
            &["recommend"],
            &["inspect", "--contracts"],
        ] {
            assert_eq!(unread(&p, args), expected, "{args:?}");
        }
    }
}

/// One configuration, one the command line names, a `pyproject.toml` without a key for heki, and
/// the configuration of a folder below the root warn of nothing.
#[test]
fn one_configuration_does_not() {
    let p = Project::new("disc_one_configuration");
    p.write("app.py", "x = 1\n").write(
        "pyproject.toml",
        "[tool.heki.lint]\nselect = [\"MUT101\"]\n",
    );
    let none: [String; 0] = [];
    assert_eq!(unread(&p, &["check"]), none);
    p.write("heki.toml", "");
    for file in ["heki.toml", "pyproject.toml"] {
        assert_eq!(unread(&p, &["check", "--config", file]), none, "{file}");
    }
    for text in ["[project]\nname = \"t\"\n", "[tool.heki]\n"] {
        p.write("pyproject.toml", text);
        assert_eq!(unread(&p, &["check"]), none, "{text}");
    }
    p.write("app/heki.toml", "");
    assert_eq!(unread(&p, &["check"]), none);
    // A file the configuration includes is read, however its path is written, and the third one is
    // not.
    p.write(".heki.toml", "");
    for path in [".heki.toml", "app/../.heki.toml"] {
        p.write("heki.toml", &format!("include = [\"{path}\"]\n"));
        assert_eq!(unread(&p, &["check"]), none, "{path}");
    }
    p.write("pyproject.toml", "[tool.heki.lint]\nselect = []\n");
    let [line] = &unread(&p, &["check"])[..] else {
        panic!("one warning");
    };
    assert!(!line.contains(".heki.toml"), "{line}");
}

/// A second name of the configuration heki reads is no second configuration.
#[cfg(unix)]
#[test]
fn a_link_to_the_configuration_does_not_warn() {
    let p = Project::new("disc_linked_configuration");
    p.write("app.py", "x = 1\n").write("heki.toml", "");
    std::os::unix::fs::symlink("heki.toml", p.dir.join(".heki.toml")).unwrap();
    assert_eq!(unread(&p, &["check"]), [""; 0]);
}
