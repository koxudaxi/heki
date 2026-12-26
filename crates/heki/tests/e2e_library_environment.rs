//! The Python environment library types are read from: `python` and `discover-python` of
//! `[tool.heki.library-types]`, `--python`, `--discover-python` and `--no-discover-python`, the
//! discovery steps in order and the environments they pass over, the layouts read from files
//! (`pyvenv.cfg`, prefixes, interpreters, `.pth` files), and `heki library-types show`, over
//! environments generated in temporary directories.

mod common;

use common::{Project, heki_command, output};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variables discovery reads: each test sets the ones it needs on a command without them.
const VARS: [&str; 4] = [
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "CONDA_DEFAULT_ENV",
    "_CONDA_ROOT",
];

const OPT_IN: &str = "[tool.heki.library-types]\ndiscover-python = true\n";
const SITE: &str = "lib/python3.12/site-packages";

fn bare(mut command: Command) -> Command {
    for var in VARS {
        command.env_remove(var);
    }
    command
}

/// `heki <args>` in `p` with exactly the discovery variables `vars`, `(code, stdout, stderr)`
/// with `\` written as `/`.
fn run_in(p: &Project, args: &[&str], vars: &[(&str, &Path)]) -> (i32, String, String) {
    let mut command = bare(heki_command());
    command.args(args).current_dir(&p.dir);
    for (name, value) in vars {
        command.env(name, value);
    }
    slashed(output(&mut command))
}

fn slashed((code, out, err): (i32, String, String)) -> (i32, String, String) {
    (code, out.replace('\\', "/"), err.replace('\\', "/"))
}

fn show(p: &Project, extra: &[&str], vars: &[(&str, &Path)]) -> String {
    let mut args = vec!["library-types", "show"];
    args.extend_from_slice(extra);
    let (code, out, err) = run_in(p, &args, vars);
    assert_eq!(code, 0, "{out}{err}");
    out
}

fn chosen_by(out: &str) -> &str {
    (out.lines())
        .find_map(|line| line.strip_prefix("Chosen by: "))
        .unwrap_or_else(|| panic!("no environment chosen:\n{out}"))
}

/// A project with `config` in its `pyproject.toml` and a module importing `pkg`.
fn project(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"app\"\nversion = \"0\"\n\n{config}"),
    )
    .write(
        "app.py",
        "import pkg\n\n\ndef run():\n    return pkg.get()\n",
    );
    p
}

/// A virtual environment of Python 3.12 at `rel` under `p`, with `extra` lines in `pyvenv.cfg`.
fn venv(p: &Project, rel: &str, extra: &str) -> PathBuf {
    p.write(
        &format!("{rel}/pyvenv.cfg"),
        &format!(
            "home = /nonexistent/bin\n\nimplementation = CPython\nversion_info = 3.12.4\n{extra}"
        ),
    )
    .write(&format!("{rel}/bin/python"), "")
    .write(&format!("{rel}/{SITE}/.keep"), "");
    p.dir.join(rel)
}

/// A Conda prefix of Python 3.12 at `rel` under `p`.
fn conda(p: &Project, rel: &str) -> PathBuf {
    p.write(&format!("{rel}/bin/python"), "")
        .write(&format!("{rel}/conda-meta/history"), "")
        .write(&format!("{rel}/{SITE}/.keep"), "");
    p.dir.join(rel)
}

/// The cells of a row of `heki library-types show`: the text between runs of two spaces or more.
fn cells(row: &str) -> Vec<&str> {
    (row.trim().split("  "))
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .collect()
}

#[test]
fn without_the_table_no_environment_is_read() {
    let p = project("env_off", "");
    venv(&p, ".venv", "");
    p.write(
        &format!(".venv/{SITE}/pkg/__init__.pyi"),
        "def get() -> int: ...\n",
    )
    .write(&format!(".venv/{SITE}/pkg/py.typed"), "");
    let active = venv(&p, "active", "");
    let with = run_in(&p, &["check"], &[("VIRTUAL_ENV", &active)]);
    std::fs::remove_dir_all(p.dir.join(".venv")).unwrap();
    std::fs::remove_dir_all(&active).unwrap();
    let without = run_in(&p, &["check"], &[]);
    assert_eq!(with, without);
    let out = show(&p, &[], &[]);
    assert!(
        out.starts_with("No environment: the project reads no library types"),
        "{out}"
    );
    // `--python` alone does not opt in: the project decides.
    let (code, out, err) = run_in(&p, &["check", "--python", "active"], &[]);
    assert_eq!((code, out), (without.0, without.1));
    assert!(
        err.contains("warning: `--python` is taken only when the project reads library types"),
        "{err}"
    );
}

#[test]
fn discovery_takes_the_steps_in_order() {
    let p = project("env_order", OPT_IN);
    let outside = Project::new("env_order_outside");
    venv(&p, ".venv", "");
    assert_eq!(
        chosen_by(&show(&p, &[], &[])),
        "`.venv` in the project root"
    );
    let child = conda(&outside, "conda/envs/child");
    let conda_vars = |name: &'static str| -> Vec<(&'static str, PathBuf)> {
        vec![
            ("CONDA_PREFIX", child.clone()),
            ("CONDA_DEFAULT_ENV", PathBuf::from(name)),
        ]
    };
    let run_vars = |vars: Vec<(&'static str, PathBuf)>| -> String {
        let refs: Vec<(&str, &Path)> = vars.iter().map(|(n, v)| (*n, v.as_path())).collect();
        show(&p, &[], &refs)
    };
    let out = run_vars(conda_vars("child"));
    assert_eq!(
        chosen_by(&out),
        "`CONDA_PREFIX`, a Conda environment that is not a base one"
    );
    assert!(
        out.contains("conda/envs/child/lib/python3.12/site-packages"),
        "{out}"
    );
    // A base environment is shared by every project: never taken.
    let out = run_vars(conda_vars("base"));
    assert_eq!(chosen_by(&out), "`.venv` in the project root", "{out}");
    assert!(
        out.contains("a base Conda environment is shared by every project"),
        "{out}"
    );
    let mut by_root = conda_vars("main");
    by_root.push(("_CONDA_ROOT", child.clone()));
    assert_eq!(chosen_by(&run_vars(by_root)), "`.venv` in the project root");
    // A Pixi environment is never a base one.
    outside.write("conda/envs/child/conda-meta/pixi", "");
    assert_eq!(
        chosen_by(&run_vars(conda_vars("base"))),
        "`CONDA_PREFIX`, a Pixi environment"
    );
    // A prefix without a Python is not an environment.
    let empty = outside.dir.join("conda/envs/empty");
    std::fs::create_dir_all(&empty).unwrap();
    let out = run_vars(vec![
        ("CONDA_PREFIX", empty),
        ("CONDA_DEFAULT_ENV", "e".into()),
    ]);
    assert_eq!(chosen_by(&out), "`.venv` in the project root");
    assert!(out.contains("passed over: it holds no Python"), "{out}");
    // `VIRTUAL_ENV` before Conda.
    let active = venv(&outside, "active", "");
    let mut both = conda_vars("child");
    both.push(("VIRTUAL_ENV", active.clone()));
    assert_eq!(chosen_by(&run_vars(both)), "`VIRTUAL_ENV`");
    // ty's environment before `VIRTUAL_ENV`, `ty.toml` before `pyproject.toml`.
    venv(&p, "tyenv", "");
    venv(&p, "tyenv2", "");
    p.write(
        "pyproject.toml",
        &format!("{OPT_IN}\n[tool.ty.environment]\npython = \"tyenv\"\n"),
    );
    let venv_var = vec![("VIRTUAL_ENV", active.clone())];
    let out = run_vars(venv_var.clone());
    assert!(
        chosen_by(&out).starts_with("ty's `environment.python` in "),
        "{out}"
    );
    assert!(chosen_by(&out).ends_with("pyproject.toml"), "{out}");
    assert!(out.contains("tyenv/lib/python3.12/site-packages"), "{out}");
    p.write("ty.toml", "[environment]\npython = \"tyenv2\"\n");
    let out = run_vars(venv_var.clone());
    assert!(chosen_by(&out).ends_with("ty.toml"), "{out}");
    // `python` before discovery, `--python` before `python`.
    p.write(
        "pyproject.toml",
        "[tool.heki.library-types]\npython = \"tyenv\"\ndiscover-python = true\n",
    );
    assert_eq!(
        chosen_by(&run_vars(venv_var.clone())),
        "`python` in `[tool.heki.library-types]`"
    );
    let refs = [("VIRTUAL_ENV", active.as_path())];
    let out = show(&p, &["--python", "tyenv2"], &refs);
    assert_eq!(
        chosen_by(&out),
        "`--python` (or the editor's `python` option)"
    );
    assert!(out.contains("tyenv2/lib/python3.12/site-packages"), "{out}");
}

#[test]
fn the_command_line_turns_discovery_on_and_off() {
    let p = project("env_flags", OPT_IN);
    venv(&p, ".venv", "");
    let out = show(&p, &["--no-discover-python"], &[]);
    assert!(out.starts_with("No environment:"), "{out}");
    let out = show(&p, &["--no-discover-python", "--discover-python"], &[]);
    assert_eq!(chosen_by(&out), "`.venv` in the project root");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\nversion = \"0\"\n",
    );
    assert_eq!(
        chosen_by(&show(&p, &["--discover-python"], &[])),
        "`.venv` in the project root"
    );
    // `--python` with discovery from the command line.
    let other = venv(&p, "other", "");
    let path = other.to_string_lossy().into_owned();
    let out = show(&p, &["--discover-python", "--python", &path], &[]);
    assert_eq!(
        chosen_by(&out),
        "`--python` (or the editor's `python` option)"
    );
}

#[test]
fn nothing_found_warns_once_and_changes_no_report() {
    // Discovery does not climb: a `.venv` above the project root is another project's.
    let outer = Project::new("env_missing");
    venv(&outer, ".venv", "");
    let app = "import pkg\n\n\ndef run():\n    return pkg.get()\n";
    outer
        .write(
            "sub/pyproject.toml",
            &format!("[project]\nname = \"app\"\nversion = \"0\"\n\n{OPT_IN}"),
        )
        .write("sub/app.py", app);
    let p = Project {
        dir: outer.dir.join("sub"),
    };
    let (code, out, err) = run_in(&p, &["check"], &[]);
    let off = project("env_missing_off", "");
    let (off_code, off_out, _) = run_in(&off, &["check"], &[]);
    assert_eq!((code, out), (off_code, off_out));
    let warnings: Vec<&str> = (err.lines())
        .filter(|l| l.starts_with("warning: no Python environment"))
        .collect();
    assert_eq!(warnings.len(), 1, "{err}");
    assert!(
        warnings[0].contains("ty's `environment.python`, `VIRTUAL_ENV`"),
        "{err}"
    );
    let out = show(&p, &[], &[]);
    assert!(
        out.starts_with("No environment found.\n\nTried, in order\n  1. "),
        "{out}"
    );
    // `--watch` selects the environment too, when it starts.
    let mut watch = bare(heki_command());
    watch
        .args(["check", "--watch"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0");
    let (code, _, err) = slashed(output(&mut watch));
    assert_eq!(code, 0, "{err}");
    let warnings = err.matches("warning: no Python environment").count();
    assert_eq!(warnings, 1, "{err}");
    std::mem::forget(p);
}

#[test]
fn a_path_that_is_no_environment_is_an_error() {
    let p = project(
        "env_bad",
        "[tool.heki.library-types]\npython = \"missing\"\n",
    );
    let (code, _, err) = run_in(&p, &["check"], &[]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("the Python environment of `[tool.heki.library-types]`"),
        "{err}"
    );
    assert!(err.contains("missing: no such file or directory"), "{err}");
    // The plan's `venv` key is not one.
    p.write(
        "pyproject.toml",
        "[tool.heki.library-types]\nvenv = \".venv\"\n",
    );
    let (code, _, err) = run_in(&p, &["check"], &[]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("venv"), "{err}");
    // A prefix with two versions and nothing naming one.
    p.write(
        "pyproject.toml",
        "[tool.heki.library-types]\npython = \"prefix\"\n",
    )
    .write("prefix/lib/python3.12/site-packages/.keep", "")
    .write("prefix/lib/python3.13/site-packages/.keep", "");
    let (code, _, err) = run_in(&p, &["check"], &[]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("several Python versions"), "{err}");
    p.write("prefix/conda-meta/python-3.13.1-h123_0.json", "{}");
    let out = show(&p, &[], &[]);
    assert!(out.contains("prefix/lib/python3.13/site-packages"), "{out}");
    assert!(!out.contains("python3.12"), "{out}");
}

/// Every command that takes `--python` loads the project, and the load selects the environment:
/// a path that is no environment fails each of them, and `--python` replaces it for each.
#[test]
fn every_command_that_loads_the_project_selects_the_environment() {
    let p = project(
        "env_commands",
        "[tool.heki.library-types]\npython = \"missing\"\n",
    );
    venv(&p, "env", "");
    let commands: [&[&str]; 8] = [
        &["check"],
        &["check", "--watch"],
        &["recommend"],
        &["inspect", "run"],
        &["baseline", "upgrade"],
        &["dump-recommend-facts"],
        &["dump-open-premises"],
        &["library-types", "show"],
    ];
    let problem = "the Python environment of `[tool.heki.library-types]`";
    for args in commands {
        let run = |extra: &[&str]| {
            let mut command = bare(heki_command());
            command
                .args(args)
                .args(extra)
                .current_dir(&p.dir)
                .env("HEKI_WATCH_MAX_RUNS", "0");
            slashed(output(&mut command))
        };
        let (code, _, err) = run(&[]);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains(problem), "{args:?}: {err}");
        let (_, _, err) = run(&["--python", "env"]);
        assert!(!err.contains(problem), "{args:?} --python env: {err}");
    }
}

#[test]
fn heki_s_own_tool_environment_is_passed_over() {
    let p = project("env_tool", OPT_IN);
    venv(&p, ".venv", "");
    let outside = Project::new("env_tool_outside");
    let hook = venv(&outside, "hook", "");
    let exe = hook
        .join("bin")
        .join(format!("heki{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(common::heki_exe(), &exe).unwrap();
    let run = |venv: &Path| {
        let mut command = bare(Command::new(&exe));
        command
            .args(["library-types", "show"])
            .current_dir(&p.dir)
            .env("HEKI_NO_CACHE", "true")
            .env("VIRTUAL_ENV", venv);
        slashed(output(&mut command))
    };
    let (code, out, _) = run(&hook);
    assert_eq!(code, 0, "{out}");
    assert_eq!(chosen_by(&out), "`.venv` in the project root");
    assert!(
        out.contains("it holds the running heki and is outside the project"),
        "{out}"
    );
    // An overlay over another environment (`uv run --with heki`) is taken.
    let base = venv(&outside, "base", "");
    outside.write(
        "hook/pyvenv.cfg",
        &format!(
            "home = /nonexistent/bin\nversion_info = 3.12.4\nextends-environment = {}\n",
            base.display()
        ),
    );
    let (_, out, _) = run(&hook);
    assert_eq!(chosen_by(&out), "`VIRTUAL_ENV`");
    let hook_site = out.find("hook/lib/python3.12/site-packages").expect(&out);
    let base_site = out.find("base/lib/python3.12/site-packages").expect(&out);
    assert!(hook_site < base_site, "{out}");
}

#[test]
fn layouts_are_read_from_files() {
    let p = project(
        "env_layouts",
        "[tool.heki.library-types]\npython = \"env/bin/python\"\n",
    );
    let outside = Project::new("env_layouts_base");
    outside.write(&format!("usr/{SITE}/.keep"), "");
    venv(
        &p,
        "env",
        &format!(
            "include-system-site-packages = true\nhome = {}\n",
            outside.dir.join("usr/bin").display()
        ),
    );
    p.write("env/lib64/python3.12/site-packages/.keep", "");
    let out = show(&p, &[], &[]);
    assert!(
        out.contains("Environment: ") && out.contains("(virtual environment, Python 3.12)"),
        "{out}"
    );
    let own = out.find("env/lib/python3.12/site-packages").expect(&out);
    let lib64 = out.find("env/lib64/python3.12/site-packages").expect(&out);
    let base = out.find("usr/lib/python3.12/site-packages").expect(&out);
    assert!(own < lib64 && lib64 < base, "{out}");
    // A Windows layout, read the same way on every platform.
    p.write("win/Scripts/python.exe", "")
        .write("win/Lib/site-packages/.keep", "")
        .write("win/pyvenv.cfg", "home = C:\\Python312\nversion = 3.12.1\n");
    let out = show(&p, &["--python", "win/Scripts/python.exe"], &[]);
    assert!(out.contains("win/Lib/site-packages"), "{out}");
    // A Windows base interpreter keeps `python.exe` in its prefix, so `home` is the prefix.
    outside.write("Python312/Lib/site-packages/.keep", "");
    p.write(
        "win/pyvenv.cfg",
        &format!(
            "home = {}\nversion = 3.12.1\ninclude-system-site-packages = true\n",
            outside.dir.join("Python312").display()
        ),
    );
    let out = show(&p, &["--python", "win/Scripts/python.exe"], &[]);
    let own = out.find("win/Lib/site-packages").expect(&out);
    let base = out.find("Python312/Lib/site-packages").expect(&out);
    assert!(own < base, "{out}");
    // A free-threaded build, and a prefix that is no virtual environment.
    p.write("ft/bin/python3", "")
        .write("ft/lib/python3.14t/site-packages/.keep", "");
    let out = show(&p, &["--python", "ft"], &[]);
    assert!(
        out.contains("(prefix, Python 3.14)") && out.contains("ft/lib/python3.14t/site-packages"),
        "{out}"
    );
}

#[test]
fn an_interpreter_path_without_a_directory_part_is_read_from_the_current_directory() {
    let p = project("env_relative_exe", OPT_IN);
    p.write("win/python.exe", "")
        .write("win/Lib/site-packages/.keep", "")
        .write("unix/bin/python", "")
        .write(&format!("unix/{SITE}/.keep"), "");
    for (cwd, python, site) in [
        ("win", "python.exe", "Lib/site-packages"),
        ("unix", "bin/python", SITE),
    ] {
        let mut command = bare(heki_command());
        command
            .args(["library-types", "show", "--python", python, ".."])
            .current_dir(p.dir.join(cwd));
        let (code, out, err) = slashed(output(&mut command));
        assert_eq!(code, 0, "{python}: {err}");
        assert!(out.starts_with("Environment: . (prefix"), "{python}: {out}");
        assert!(out.contains(&format!("\n  ./{site}\n")), "{python}: {out}");
    }
}

#[test]
fn pth_files_add_roots_as_site_reads_them() {
    let p = project("env_pth", OPT_IN);
    let outside = Project::new("env_pth_roots");
    venv(&p, ".venv", "");
    for dir in ["a", "b", "rel", "hidden", "bad"] {
        outside.write(&format!("{dir}/.keep"), "");
    }
    p.write("member/.keep", "");
    let site = p.dir.join(".venv").join(SITE);
    let abs = |dir: &str| outside.dir.join(dir).display().to_string();
    p.write(
        &format!(".venv/{SITE}/b.pth"),
        &format!(
            "# a comment\n\n{}\nimport os; os.environ\n{}\n",
            abs("b"),
            abs("a")
        ),
    )
    .write(
        &format!(".venv/{SITE}/a.pth"),
        &format!(
            "\u{feff}{}\n{}\n{}\n",
            abs("a"),
            abs("missing"),
            p.dir.join("member").display()
        ),
    )
    .write(&format!(".venv/{SITE}/.hidden.pth"), &abs("hidden"))
    .write(&format!(".venv/{SITE}/__editable___pkg_finder.py"), "")
    .write(
        &format!(".venv/{SITE}/__editable__.pkg.pth"),
        "import __editable___pkg_finder; __editable___pkg_finder.install()\n",
    );
    let rel = pathdiff(&outside.dir.join("rel"), &site);
    p.write(&format!(".venv/{SITE}/c.pth"), &format!("{rel}\n"));
    std::fs::write(site.join("d.pth"), b"\xff\n").unwrap();
    let out = show(&p, &[], &[]);
    let roots: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("Module roots"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .collect();
    assert_eq!(roots.len(), 4, "{out}");
    assert!(
        roots[0].ends_with(".venv/lib/python3.12/site-packages"),
        "{out}"
    );
    assert!(
        roots[1].contains("env_pth_roots")
            && roots[1].contains("/a (from ")
            && roots[1].ends_with("a.pth)"),
        "{out}"
    );
    assert!(
        roots[2].contains("/b (from ") && roots[2].ends_with("b.pth)"),
        "{out}"
    );
    assert!(
        roots[3].contains("rel (from ") && roots[3].ends_with("c.pth)"),
        "{out}"
    );
    assert!(!out.contains("hidden"), "{out}");
    assert!(out.contains("d.pth is not UTF-8 and was not read"), "{out}");
    assert!(
        out.contains("inside the project: its modules are the project's own"),
        "{out}"
    );
    assert!(
        out.contains("__editable___pkg_finder.py is an import hook of an editable install"),
        "{out}"
    );
}

#[test]
fn pth_lines_keep_their_leading_whitespace_and_are_judged_as_written() {
    let p = project("env_pth_space", OPT_IN);
    let outside = Project::new("env_pth_space_env");
    venv(&outside, "env", "");
    let site = format!("env/{SITE}");
    for dir in [" lead", "trail", " #hash", "cr_a", "cr_b"] {
        outside.write(&format!("{site}/{dir}/.keep"), "");
    }
    // A name starts at its first character, also when that is a space or follows one: `site`
    // judges `#` and `import` on the line as written and drops only trailing whitespace.
    outside
        .write(
            &format!("{site}/a.pth"),
            "# comment\n lead\ntrail \t\n #hash\n",
        )
        // Lines end with `\r` too, as universal newlines read them.
        .write(&format!("{site}/b.pth"), "cr_a\rcr_b\r\n");
    let python = outside.dir.join("env").to_string_lossy().into_owned();
    let out = show(&p, &["--python", &python], &[]);
    let roots: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("Module roots"))
        .skip(2)
        .take_while(|l| l.starts_with("  "))
        .map(|l| {
            let (_, name) = l.split_once("site-packages/").expect(l);
            name.split(" (from ").next().expect(l)
        })
        .collect();
    assert_eq!(roots, [" lead", "trail", " #hash", "cr_a", "cr_b"], "{out}");
}

/// `to` relative to `from`, through the root, for a relative `.pth` line.
fn pathdiff(to: &Path, from: &Path) -> String {
    let ups = from.components().count() - 1;
    let mut rel = "../".repeat(ups);
    let to = to.to_string_lossy().replace('\\', "/");
    let to = to.split_once(':').map_or(to.as_str(), |(_, rest)| rest);
    rel.push_str(to.trim_start_matches('/'));
    rel
}

#[test]
fn declarations_prefer_stub_packages() {
    let p = project("env_decls", OPT_IN);
    let outside = Project::new("env_decls_pth");
    venv(&p, ".venv", "");
    outside
        .write("root/pkg/__init__.pyi", "def get() -> int: ...\n")
        .write("root/only.pyi", "x: int\n")
        .write("root/plain/__init__.py", "");
    p.write(
        &format!(".venv/{SITE}/z.pth"),
        &format!("{}\n", outside.dir.join("root").display()),
    )
    .write(
        &format!(".venv/{SITE}/pkg-stubs/__init__.pyi"),
        "def get() -> str: ...\n",
    )
    .write(&format!(".venv/{SITE}/typed/__init__.pyi"), "")
    .write(&format!(".venv/{SITE}/typed/py.typed"), "");
    let out = show(&p, &[], &[]);
    let decls: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("Declarations"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .collect();
    assert_eq!(decls.len(), 3, "{out}");
    assert!(
        matches!(cells(decls[0])[..], ["only", path, "module"] if path.ends_with("only.pyi")),
        "{out}"
    );
    assert!(
        matches!(cells(decls[1])[..], ["pkg", path, "stub package"] if path.ends_with("pkg-stubs")),
        "{out}"
    );
    assert_eq!(cells(decls[2])[0], "typed", "{out}");
}

#[test]
fn scripts_with_inline_metadata_do_not_take_the_project_venv() {
    let p = project("env_script", OPT_IN);
    venv(&p, ".venv", "");
    p.write(
        "tool.py",
        "# /// script\n# dependencies = [\"pkg\"]\n# ///\nimport pkg\n",
    );
    let out = show(&p, &["tool.py", "app.py"], &[]);
    assert!(out.contains("tool.py: has inline script metadata (`# /// script`), so the project's `.venv` is not its environment"), "{out}");
    assert!(out.contains("app.py: takes this environment"), "{out}");
    // An environment the shell activated is the script's too.
    let active = venv(&p, "active", "");
    let out = show(&p, &["tool.py"], &[("VIRTUAL_ENV", &active)]);
    assert!(out.contains("tool.py: takes this environment"), "{out}");
}

#[test]
fn a_file_among_the_paths_is_read_in_its_declared_encoding_or_is_an_error() {
    let p = project("env_encoding", OPT_IN);
    venv(&p, ".venv", "");
    // Latin-1 text under a PEP 263 declaration, with a script block that is no UTF-8.
    std::fs::write(
        p.dir.join("latin.py"),
        b"# -*- coding: latin-1 -*-\n# /// script\n# dependencies = [\"pkg\"]\n# caf\xe9\n# ///\nimport pkg\n",
    )
    .unwrap();
    let out = show(&p, &["latin.py"], &[]);
    assert!(
        out.contains("latin.py: has inline script metadata (`# /// script`)"),
        "{out}"
    );
    // Bytes that are no text in the declared (here the default) encoding are not a file without
    // metadata: the command fails and names the file.
    std::fs::write(p.dir.join("bad.py"), b"x = '\xff'\n").unwrap();
    let (code, out, err) = run_in(&p, &["library-types", "show", "bad.py"], &[]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.contains("bad.py"), "{err}");
    assert!(!out.contains("takes this environment"), "{out}");
}

#[test]
fn candidates_that_are_no_environment_are_passed_over_with_a_note() {
    let p = project("env_notes", OPT_IN);
    venv(&p, ".venv", "");
    let outside = Project::new("env_notes_outside");
    let gone = outside.dir.join("gone");
    let out = show(&p, &[], &[("VIRTUAL_ENV", &gone), ("_CONDA_ROOT", &gone)]);
    assert_eq!(chosen_by(&out), "`.venv` in the project root");
    assert!(
        out.contains("gone passed over: no such file or directory"),
        "{out}"
    );
    // A Conda root that does not exist is compared as written.
    let child = conda(&outside, "child");
    let vars = [
        ("CONDA_PREFIX", child.as_path()),
        ("_CONDA_ROOT", gone.as_path()),
    ];
    assert!(chosen_by(&show(&p, &[], &vars)).starts_with("`CONDA_PREFIX`"));
    // An environment of another version than its `pyvenv.cfg` names, one without a `lib`, and
    // extended or base environments without site-packages.
    p.write("v13/pyvenv.cfg", "version = 3.13.0\n")
        .write(&format!("v13/{SITE}/.keep"), "")
        .write("nolib/pyvenv.cfg", "version = 3.12.0\n");
    let (code, _, err) = run_in(&p, &["check", "--python", "v13"], &[]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("no site-packages for Python 3.13 (found python3.12)"),
        "{err}"
    );
    let (code, _, err) = run_in(&p, &["check", "--python", "nolib"], &[]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("no `lib/python3.X/site-packages` or `Lib/site-packages` in"),
        "{err}"
    );
    venv(
        &p,
        "overlay",
        &format!(
            "extends-environment = {}\ninclude-system-site-packages = true\n",
            gone.display()
        ),
    );
    let out = show(&p, &["--python", "overlay"], &[]);
    assert!(
        out.contains("the extended environment") && out.contains("has no site-packages"),
        "{out}"
    );
    assert!(
        out.contains("the base interpreter's prefix /nonexistent has no site-packages"),
        "{out}"
    );
    // A Windows Conda prefix keeps `python.exe` at its top, and a directory named like a `.pth`
    // file is not one.
    p.write("conda-win/python.exe", "")
        .write("conda-win/Lib/site-packages/dir.pth/.keep", "");
    let out = show(&p, &["--python", "conda-win/python.exe"], &[]);
    assert!(
        out.contains("(prefix)") && out.contains("conda-win/Lib/site-packages"),
        "{out}"
    );
}

#[test]
fn show_names_the_declarations_that_are_stopped_or_replace_bundled_stubs() {
    let p = project("env_stops", OPT_IN);
    venv(&p, ".venv", "");
    for (path, text) in [
        ("json/__init__.pyi", "def dumps(obj: object) -> str: ...\n"),
        (
            "requests-stubs/__init__.pyi",
            "def get(url: str) -> int: ...\n",
        ),
        ("dateutil-stubs/__init__.pyi", ""),
        ("mylib.pyi", "def run() -> int: ...\n"),
    ] {
        p.write(&format!(".venv/{SITE}/{path}"), text);
    }
    let out = show(&p, &[], &[]);
    let line = |name: &str| {
        (out.lines())
            .find(|l| l.starts_with("  ") && cells(l)[0] == name)
            .map(cells)
            .unwrap_or_else(|| panic!("no line for {name}:\n{out}"))
    };
    assert!(
        line("json")[2] == "package, stopped: a standard-library name",
        "{out}"
    );
    assert!(
        line("requests")[2] == "stub package, stopped: registered in heki's catalog",
        "{out}"
    );
    assert!(
        line("dateutil")[2] == "stub package, replaces the bundled stubs of python-dateutil",
        "{out}"
    );
    assert!(
        line("mylib")[2] == "module" && line("mylib")[1].ends_with("mylib.pyi"),
        "{out}"
    );
    let colored = show(&p, &["--color", "always"], &[]);
    for styled in [
        "\x1b[1mEnvironment:\x1b[0m \x1b[1m",
        "\n\x1b[1mDeclarations (.pyi), by top-level name\x1b[0m\n",
        "\x1b[2mpackage, stopped: a standard-library name\x1b[0m\n",
    ] {
        assert!(colored.contains(styled), "{styled:?} in\n{colored}");
    }
    assert_eq!(common::uncolored(&colored), out);
}

/// A package of the environment declaring a function whose result is a blocking connection.
const CONNECTS: &str = "import sqlite3\n\ndef connect() -> sqlite3.Connection: ...\n";

/// A waiting call on the event loop, when `envlib.connect()` is typed: one `EFF101` report.
const CALLS: &str =
    "import envlib\n\n\nasync def rows() -> None:\n    envlib.connect().execute(\"select 1\")\n";

/// The `(file, line)` of each `EFF101` report of `heki check` in `p`.
fn blocking(p: &Project, extra: &[&str], vars: &[(&str, &Path)]) -> Vec<(String, u64)> {
    let mut args = vec!["check", "--output-format", "json", "--select", "EFF101"];
    args.extend_from_slice(extra);
    let (code, out, err) = run_in(p, &args, vars);
    assert!(code == 0 || code == 1, "{out}{err}");
    let diags: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    let mut found: Vec<(String, u64)> = (diags.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            assert!(
                message.contains("`sqlite3.Connection.execute`"),
                "{message}"
            );
            let file = d["path"].as_str().unwrap().replace('\\', "/");
            (file, d["line"].as_u64().unwrap())
        })
        .collect();
    found.sort();
    found
}

fn at(file: &str, line: u64) -> (String, u64) {
    (file.to_owned(), line)
}

#[test]
fn calls_into_the_environment_are_typed_only_when_the_project_reads_it() {
    let p = project("env_rows", OPT_IN);
    venv(&p, ".venv", "");
    // The package re-exports the function of its submodule.
    p.write(
        &format!(".venv/{SITE}/envlib/__init__.pyi"),
        "from envlib.db import connect as connect\n",
    )
    .write(&format!(".venv/{SITE}/envlib/db.pyi"), CONNECTS)
    .write("app.py", CALLS);
    assert_eq!(blocking(&p, &[], &[]), vec![at("app.py", 5)]);
    assert_eq!(blocking(&p, &["--no-discover-python"], &[]), vec![]);
    let off = project("env_rows_off", "");
    venv(&off, ".venv", "");
    off.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), CONNECTS)
        .write("app.py", CALLS);
    assert_eq!(blocking(&off, &[], &[]), vec![]);
    assert_eq!(
        blocking(&off, &["--discover-python"], &[]),
        vec![at("app.py", 5)]
    );
    // A stub package answers before the package, from any root.
    p.write(
        &format!(".venv/{SITE}/envlib-stubs/__init__.pyi"),
        "def connect() -> int: ...\n",
    );
    assert_eq!(blocking(&p, &[], &[]), vec![]);
    // A project module of the package's name is the module the import binds.
    off.write("envlib/__init__.py", "def connect():\n    return 1\n");
    assert_eq!(blocking(&off, &["--discover-python"], &[]), vec![]);
}

#[test]
fn a_script_with_inline_metadata_is_typed_without_the_project_venv() {
    let p = project("env_rows_script", OPT_IN);
    let dot_venv = venv(&p, ".venv", "");
    p.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), CONNECTS)
        .write("app.py", CALLS)
        .write(
            "tool.py",
            &format!("# /// script\n# dependencies = [\"envlib\"]\n# ///\n{CALLS}"),
        );
    assert_eq!(blocking(&p, &[], &[]), vec![at("app.py", 5)]);
    // The environment the shell activated is the script's too, also when it is the `.venv`.
    assert_eq!(
        blocking(&p, &[], &[("VIRTUAL_ENV", &dot_venv)]),
        vec![at("app.py", 5), at("tool.py", 8)]
    );
}

#[test]
fn standard_library_and_catalog_names_are_never_read_from_the_environment() {
    let p = project("env_rows_stopped", OPT_IN);
    venv(&p, ".venv", "");
    let returns =
        |name: &str| format!("import sqlite3\n\ndef {name}(x: str) -> sqlite3.Connection: ...\n");
    p.write(&format!(".venv/{SITE}/json/__init__.pyi"), &returns("loads"))
        .write(&format!(".venv/{SITE}/shlex-stubs/__init__.pyi"), &returns("quote"))
        .write(&format!(".venv/{SITE}/pydantic/__init__.pyi"), &returns("connect"))
        .write(&format!(".venv/{SITE}/envlib/__init__.pyi"), &returns("connect"))
        .write(
            "app.py",
            "import json\nimport shlex\n\nimport envlib\nimport pydantic\n\n\nasync def rows() -> None:\n    json.loads(\"x\").execute(\"select 1\")\n    shlex.quote(\"x\").execute(\"select 1\")\n    pydantic.connect(\"x\").execute(\"select 1\")\n    envlib.connect(\"x\").execute(\"select 1\")\n",
        );
    assert_eq!(blocking(&p, &[], &[]), vec![at("app.py", 12)]);
}

/// A boundary that reports each call in `app` heki cannot resolve.
const REPORTS_UNRESOLVED: &str = "[[tool.heki.effect-boundaries]]\nname = \"resolved\"\nscopes = [\"app.*\"]\nforbid-writes = [\"Field.required\"]\nunresolved = \"report\"\n";

/// The lines of `app.py` with a call the boundary reports heki cannot resolve.
fn unresolved(p: &Project) -> Vec<u64> {
    let (code, out, err) = run_in(p, &["check", "--output-format", "json"], &[]);
    assert!(code == 0 || code == 1, "{out}{err}");
    let diags: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    let mut lines: Vec<u64> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    lines.dedup();
    lines
}

#[test]
fn declarations_that_give_no_rows_still_replace_the_bundled_stubs() {
    let p = project("env_rows_empty", &format!("{OPT_IN}\n{REPORTS_UNRESOLVED}"));
    venv(&p, ".venv", "");
    p.write(
        "app.py",
        "from dateutil import parser\n\n\ndef stamp(text: str) -> str:\n    return parser.isoparse(text).isoformat()\n",
    );
    assert_eq!(
        unresolved(&p),
        Vec::<u64>::new(),
        "the bundled stubs answer"
    );
    p.write(&format!(".venv/{SITE}/dateutil-stubs/__init__.pyi"), "");
    assert_eq!(unresolved(&p), vec![5], "an empty stub package");
    p.write(
        &format!(".venv/{SITE}/dateutil-stubs/__init__.pyi"),
        "def isoparse(:\n",
    );
    assert_eq!(
        unresolved(&p),
        vec![5],
        "a stub package that does not parse"
    );
}

/// A package of the environment whose functions, methods, attributes, and properties give a
/// `subprocess.Popen`, whose `wait` the catalog says blocks.
const PROCESSES: &str = "import subprocess\n\ndef proc() -> subprocess.Popen[bytes]: ...\n\nasync def started() -> subprocess.Popen[bytes]: ...\n\nclass Pool:\n    def acquire(self) -> subprocess.Popen[bytes]: ...\n    child: subprocess.Popen[bytes]\n    @property\n    def current(self) -> subprocess.Popen[bytes]: ...\n\ndef pool() -> Pool: ...\n";

/// Each way a type reaches a call: directly, returned by a project function, held by an
/// attribute set in `__init__`, given by a method, an attribute, or a property of a class the
/// package declares, and through a helper the coroutine calls. `NAME` is the call giving the
/// process.
const WAITS: &str = "import envlib\n\n\nasync def direct() -> None:\n    NAME.wait()\n\n\ndef helper():\n    return NAME\n\n\nasync def returned() -> None:\n    helper().wait()\n\n\nclass Holder:\n    def __init__(self) -> None:\n        self.child = NAME\n\n    async def attribute(self) -> None:\n        self.child.wait()\n\n\ndef waits() -> None:\n    NAME.wait()\n\n\nasync def chain() -> None:\n    waits()\n";

/// A report's line, certainty, and `(premise, cause)` of each open premise.
type Opened = (u64, String, Vec<(String, String)>);

/// The [`Opened`] of each `EFF101` report of `heki dump-open-premises` in `p`.
fn open_premises(p: &Project) -> Vec<Opened> {
    open_premises_of(p, "EFF101")
}

/// The [`Opened`] of each report of `rule` of `heki dump-open-premises` in `p`.
fn open_premises_of(p: &Project, rule: &str) -> Vec<Opened> {
    let (code, out, err) = run_in(p, &["dump-open-premises", "--select", rule, "."], &[]);
    assert_eq!(code, 0, "{out}{err}");
    let out: serde_json::Value = serde_json::from_str(&out).unwrap();
    let mut found: Vec<_> = (out["reports"].as_array().unwrap().iter())
        .map(|r| {
            let open = (r["open_premises"].as_array().unwrap().iter())
                .map(|o| {
                    let text = |key: &str| o[key].as_str().unwrap().to_owned();
                    (text("premise"), text("cause"))
                })
                .collect();
            let certainty = r["certainty"].as_str().unwrap().to_owned();
            (r["line"].as_u64().unwrap(), certainty, open)
        })
        .collect();
    found.sort();
    found
}

fn heuristic_by_the_environment(lines: &[u64]) -> Vec<Opened> {
    let unlocked = vec![(
        "Every implementation".to_owned(),
        "unlocked-library-type".to_owned(),
    )];
    (lines.iter())
        .map(|line| (*line, "heuristic".to_owned(), unlocked.clone()))
        .collect()
}

fn exact(lines: &[u64]) -> Vec<Opened> {
    (lines.iter())
        .map(|line| (*line, "exact".to_owned(), Vec::new()))
        .collect()
}

/// The exit code of `heki check --select EFF101` in `p`.
fn check_code(p: &Project) -> i32 {
    let (code, out, err) = run_in(p, &["check", "--select", "EFF101"], &[]);
    assert!(code == 0 || code == 1, "{out}{err}");
    code
}

/// Calls on what a class of the package gives (a method's result, an attribute, a property)
/// and on what awaiting a coroutine function of the package gives.
const POOLED: &str = "\n\nasync def method() -> None:\n    envlib.pool().acquire().wait()\n\n\nasync def read() -> None:\n    envlib.pool().child.wait()\n\n\nasync def property() -> None:\n    envlib.pool().current.wait()\n\n\nasync def awaited() -> None:\n    (await envlib.started()).wait()\n";

/// The lines of the reported calls of [`WAITS`], then of [`POOLED`] after it.
const WAITS_REPORTED: [u64; 4] = [5, 13, 21, 29];
const POOLED_REPORTED: [u64; 4] = [33, 37, 41, 45];

#[test]
fn reports_through_types_the_environment_declares_are_heuristic() {
    let p = project("env_rows_unlocked", OPT_IN);
    venv(&p, ".venv", "");
    let waits = WAITS.replace("NAME", "envlib.proc()");
    p.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), PROCESSES)
        .write("app.py", &format!("{waits}{POOLED}"));
    let mut lines = WAITS_REPORTED.to_vec();
    lines.extend(POOLED_REPORTED);
    assert_eq!(open_premises(&p), heuristic_by_the_environment(&lines));
    assert_eq!(check_code(&p), 0);
}

#[test]
fn the_same_calls_through_bundled_stubs_stay_exact() {
    let p = project("env_rows_bundled_exact", OPT_IN);
    venv(&p, ".venv", "");
    // The bundled `pexpect` stubs type `PopenSpawn.proc` as a `subprocess.Popen`. The calls on
    // what the environment's package gives stay heuristic beside them.
    let waits = (WAITS.replace("import envlib", "import envlib, pexpect.popen_spawn"))
        .replace("NAME", "pexpect.popen_spawn.PopenSpawn(\"x\").proc");
    p.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), PROCESSES)
        .write("app.py", &format!("{waits}{POOLED}"));
    // `helper()` returning the bundled attribute is not typed, so line 13 has no report.
    let mut expected = exact(&[5, 21, 29]);
    expected.extend(heuristic_by_the_environment(&POOLED_REPORTED));
    assert_eq!(open_premises(&p), expected);
    assert_eq!(check_code(&p), 1);
}

#[test]
fn a_join_with_a_type_the_environment_declares_stays_heuristic() {
    let p = project("env_rows_joined", OPT_IN);
    venv(&p, ".venv", "");
    p.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), PROCESSES)
        .write(
            "app.py",
            "import subprocess\n\nimport envlib\n\n\nasync def environment_first(flag: bool) -> None:\n    p = envlib.proc() if flag else subprocess.Popen([\"x\"])\n    p.wait()\n\n\nasync def environment_last(flag: bool) -> None:\n    p = subprocess.Popen([\"x\"]) if flag else envlib.proc()\n    p.wait()\n\n\nasync def known(flag: bool) -> None:\n    p = subprocess.Popen([\"a\"]) if flag else subprocess.Popen([\"x\"])\n    p.wait()\n",
        );
    let mut expected = heuristic_by_the_environment(&[8, 13]);
    expected.extend(exact(&[18]));
    assert_eq!(open_premises(&p), expected);
}

/// What decorates one function rests on no type the rest of the module gets from the environment.
#[test]
fn a_registered_coroutine_beside_a_type_the_environment_declares_stays_exact() {
    let p = project("env_rows_decorated", OPT_IN);
    venv(&p, ".venv", "");
    p.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), PROCESSES)
        .write(
            "app.py",
            "import time\n\nimport envlib\nfrom fastapi import FastAPI\n\napp = FastAPI()\nchild = envlib.proc()\n\n\n@app.get(\"/a\")\nasync def first() -> None:\n    time.sleep(5)\n\n\n@app.get(\"/b\")\nasync def second() -> None:\n    time.sleep(5)\n",
        );
    assert_eq!(open_premises(&p), exact(&[12, 17]));
}

/// [`PROCESSES`] with module variables: a process, and a path whose `open` touches the file
/// system.
const VARIABLES: &str =
    "\nchild: subprocess.Popen[bytes]\n\nimport pathlib\n\npath: pathlib.Path\n";

/// Calls whose receiver or callable carries no instance from the declaration to the call: a
/// bound method held in a variable, a module variable the package declares (called on, held,
/// or returned by a project function), a `functools.partial` of a method, a lambda, a module
/// global, and a nested function's closure.
const UNMARKED_VALUES: &str = "import functools\n\nimport envlib\n\n\nasync def held() -> None:\n    wait = envlib.proc().wait\n    wait()\n\n\nasync def variable() -> None:\n    envlib.child.wait()\n\n\nasync def held_variable() -> None:\n    wait = envlib.child.wait\n    wait()\n\n\ndef gives():\n    return envlib.child\n\n\nasync def returned_variable() -> None:\n    gives().wait()\n\n\nasync def partial() -> None:\n    functools.partial(envlib.proc().wait)()\n\n\nasync def lambda_call() -> None:\n    wait = lambda: envlib.child.wait()\n    wait()\n\n\nCHILD = envlib.child\n\n\nasync def global_variable() -> None:\n    CHILD.wait()\n\n\nasync def closure() -> None:\n    p = envlib.proc()\n\n    def inner() -> None:\n        p.wait()\n\n    inner()\n\n\nasync def opened() -> None:\n    envlib.path.open()\n";

/// The lines of the `EFF101` reports of [`UNMARKED_VALUES`], and of its `EFF105` report.
const UNMARKED_REPORTED: [u64; 8] = [8, 12, 17, 25, 29, 34, 41, 50];
const OPENED_REPORTED: u64 = 54;

/// Coroutines in the same module that use none of the environment's declarations.
const KNOWN: &str = "\n\nimport subprocess\nimport time\n\n\nasync def known() -> None:\n    time.sleep(1)\n    subprocess.Popen([\"x\"]).wait()\n";

#[test]
fn every_value_the_environment_types_makes_its_reports_heuristic() {
    let p = project("env_rows_unmarked_values", OPT_IN);
    venv(&p, ".venv", "");
    p.write(
        &format!(".venv/{SITE}/envlib/__init__.pyi"),
        &format!("{PROCESSES}{VARIABLES}"),
    )
    .write("app.py", UNMARKED_VALUES);
    let expected = heuristic_by_the_environment(&UNMARKED_REPORTED);
    assert_eq!(open_premises(&p), expected);
    assert_eq!(
        open_premises_of(&p, "EFF105"),
        heuristic_by_the_environment(&[OPENED_REPORTED])
    );
    let (code, out, err) = run_in(&p, &["check", "--select", "EFF101,EFF105"], &[]);
    assert_eq!(code, 0, "{out}{err}");
    // A coroutine beside them that uses no declaration of the environment keeps its exact
    // reports.
    p.write("app.py", &format!("{UNMARKED_VALUES}{KNOWN}"));
    let mut expected = expected;
    expected.extend(exact(&[62, 63]));
    assert_eq!(open_premises(&p), expected);
    assert_eq!(check_code(&p), 1);
}

/// A package of the environment giving a list, and a `sqlite3.Cursor`, whose rows are a query's.
const CONTAINERS: &str =
    "import sqlite3\n\ndef make() -> list[int]: ...\n\ndef cursor() -> sqlite3.Cursor: ...\n";

const SHAPES_HEADER: &str = "import sqlite3\n\nimport numpy as np\n\nimport envlib\n";

/// A sorted copy nothing holds (`MUT119`), an array grown in a loop over the rows of a query
/// (`DATA101`), and a list rebuilt in that loop (`OPT101`): `LIST` is the list copied, `ROWS`
/// the rows. Each shape is reported exact when the standard library gives both.
const SHAPES: &str = "\n\ndef copied() -> None:\n    LIST.copy().sort()\n\n\ndef grown():\n    arr = np.array([])\n    for _row in ROWS:\n        arr = np.append(arr, 1)\n    return arr\n\n\ndef rebuilt():\n    acc = []\n    for row in ROWS:\n        acc = acc + [row]\n    return acc\n";

/// [`SHAPES`] over what the environment's package gives, then over the standard library under
/// other names.
fn shapes_through(environment: bool) -> String {
    let (list, rows) = if environment {
        ("envlib.make()", "envlib.cursor().fetchall()")
    } else {
        (
            "sqlite3.connect(\"x\").cursor().fetchall()",
            "sqlite3.connect(\"x\").cursor().fetchall()",
        )
    };
    let shapes = SHAPES.replace("LIST", list).replace("ROWS", rows);
    if environment {
        shapes
    } else {
        shapes.replace("def ", "def known_")
    }
}

/// The lines of the reports of [`SHAPES`] over the environment (`MUT119`, `DATA101`, `OPT101`),
/// and of the copy over the standard library after it.
const SHAPES_REPORTED: [u64; 3] = [9, 15, 22];
const KNOWN_REPORTED: [u64; 3] = [27, 33, 40];

fn shapes_project(name: &str) -> Project {
    let p = project(name, OPT_IN);
    venv(&p, ".venv", "");
    p.write(&format!(".venv/{SITE}/envlib/__init__.pyi"), CONTAINERS);
    p
}

#[test]
fn reports_of_every_rule_resting_on_the_environment_are_heuristic() {
    let p = shapes_project("env_rows_every_rule");
    let known = shapes_through(false);
    p.write(
        "app.py",
        &format!("{SHAPES_HEADER}{}{known}", shapes_through(true)),
    );
    let [copied, grown, rebuilt] = SHAPES_REPORTED;
    let [known_copied, known_grown, known_rebuilt] = KNOWN_REPORTED;
    let mut expected = heuristic_by_the_environment(&[copied]);
    expected.extend(exact(&[known_copied]));
    assert_eq!(open_premises_of(&p, "MUT119"), expected);
    // The update's catalog call is not established in a function resting on the environment.
    let catalog_call = ("Reallocates".to_owned(), "not-the-catalog-call".to_owned());
    let mut expected = heuristic_by_the_environment(&[grown]);
    expected[0].2.insert(0, catalog_call);
    expected.extend(exact(&[known_grown]));
    assert_eq!(open_premises_of(&p, "DATA101"), expected);
    let mut expected = heuristic_by_the_environment(&[rebuilt]);
    expected.extend(exact(&[known_rebuilt]));
    assert_eq!(open_premises_of(&p, "OPT101"), expected);
    let (code, out, err) = run_in(&p, &["check", "--select", "MUT119,DATA101,OPT101"], &[]);
    assert_eq!(
        code, 1,
        "the standard library's reports fail the run\n{out}{err}"
    );
    p.write(
        "app.py",
        &format!("{SHAPES_HEADER}{}", shapes_through(true)),
    );
    let (code, out, err) = run_in(&p, &["check", "--select", "MUT119,DATA101,OPT101"], &[]);
    assert_eq!(code, 0, "{out}{err}");
}

#[test]
fn a_rewrite_in_a_function_resting_on_the_environment_is_not_applied_by_default() {
    let p = shapes_project("env_rows_no_default_fix");
    let source = format!("{SHAPES_HEADER}{}", shapes_through(true));
    p.write("app.py", &source);
    let fix = ["check", "--select", "OPT101", "--fix"];
    let (code, out, err) = run_in(&p, &fix, &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(p.read("app.py"), source);
    let (_, out, _) = run_in(&p, &["check", "--select", "OPT101"], &[]);
    assert!(out.contains("[proven safe; rewrite it by hand]"), "{out}");
    // The same rewrite over the standard library is applied.
    let known = shapes_through(false);
    p.write("app.py", &format!("{source}{known}"));
    let (code, out, err) = run_in(&p, &fix, &[]);
    assert_eq!(code, 0, "{out}{err}");
    let fixed = known.replace("acc = acc + [row]", "acc.append(row)");
    assert_eq!(p.read("app.py"), format!("{source}{fixed}"));
}
