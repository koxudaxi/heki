//! What kind of code a project file holds: test code, development code, and the code
//! of the packages the project distributes. The rules and contracts ask here; none decides it
//! itself.

use crate::ModuleInput;
use crate::resolver::{Distribution, ModuleLayout, ProjectDecls, module_name_for_path};
use heki_env::{HekiConfig, TestFiles, normalize_distribution};
use heki_ir::IrFunction;
use serde::Serialize;
use std::path::Path;

/// The kind of code of a project module ([`code_kind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeKind {
    /// Code of a package the project distributes.
    Package,
    /// A test module ([`is_test_module`]) inside the tree of a package the project distributes
    /// (`src/acme/tests/`, `acme/test_io.py`): it installs with the package, but is no code
    /// of it the package's users load.
    PackageTest,
    /// A test module outside the packages the project distributes, or a module outside the
    /// source roots of a src layout (`scripts/`, `tools/`, `examples/` run from the project
    /// root): no installed distribution holds it.
    Development,
    /// heki cannot tell: the project names its packages nowhere heki reads.
    Open,
}

impl CodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::PackageTest => "package test",
            Self::Development => "development",
            Self::Open => "open",
        }
    }
}

/// A test module, the only test code: a `test_*` function or `Test*` class counts only in one,
/// as the runners collect tests only from the files they are told to (pytest's `python_files`,
/// unittest's `test*.py` pattern); in any other file it is production code (a statistical
/// `test_causality`, an endpoint `test_connection`). A file pytest collects tests from by default (under a `test/` or
/// `tests/` directory, `test_*.py`, `*_test.py`) or reads fixtures from (`conftest.py`), a
/// `tests.py` (where Django's test runner, and pytest-django's usual settings, find an app's
/// tests), or a file the project's pytest settings name (`configured`).
pub fn is_test_module(rel_path: &str, configured: &TestFiles) -> bool {
    in_test_location(rel_path)
        || matches!(file_stem(rel_path), "conftest" | "tests")
        || configured.contains(rel_path)
}

/// The kind of code of the module in the project file `rel_path` (POSIX, relative to the project
/// root), named `module`, in the project `decls` declares. A file is in the tree of a package the
/// project distributes when setuptools ships it under heki's name for it by the project's
/// `[tool.setuptools.packages.find]` or `py-modules` ([`setuptools_ships`]) outside a workspace,
/// else when the build names the package or module it is in ([`named_by_settings`]), or names none,
/// or not all that heki can tell ([`Distribution::Unread`]), and the project is a src layout and
/// the file is below a source root, or its top-level package is named like the project (`[project]
/// name`, normalized): it is the package's code, or, as a test module, [`CodeKind::PackageTest`].
/// Outside every source root of a src layout, outside the packages `packages.find` finds, and a
/// test module outside the package's tree, it is development code, unless a `setup.py` at the
/// project root ([`ModuleLayout::build_script`]) may ship it (`packages=find_packages()` finds
/// `tests/`). Anything else is open: a workspace's members, a flat layout whose packages are named
/// nowhere heki reads, and a module the build leaves out of what it names.
pub fn code_kind(
    rel_path: &str,
    module: &str,
    layout: &ModuleLayout,
    cfg: &HekiConfig,
    decls: &ProjectDecls,
) -> CodeKind {
    let test = is_test_module(rel_path, &cfg.test_files);
    let in_package = match package_tree(rel_path, module, layout, cfg, decls) {
        Some(true) => true,
        // heki does not read the script, so it cannot tell that the distribution leaves the
        // file out.
        _ if layout.build_script => return CodeKind::Open,
        Some(false) => false,
        None if test => false,
        None => return CodeKind::Open,
    };
    match (in_package, test) {
        (true, false) => CodeKind::Package,
        (true, true) => CodeKind::PackageTest,
        (false, _) => CodeKind::Development,
    }
}

/// Whether the file `rel_path` of the module `module` is in the tree of a package the project
/// distributes ([`code_kind`]); `None` when heki cannot tell.
fn package_tree(
    rel_path: &str,
    module: &str,
    layout: &ModuleLayout,
    cfg: &HekiConfig,
    decls: &ProjectDecls,
) -> Option<bool> {
    // A workspace's members are distributions of their own, which the root's settings do not
    // build.
    let workspace = !layout.member_packages.is_empty()
        || layout.source_roots.iter().any(|root| root.contains('/'));
    if !workspace && let Some(shipped) = setuptools_ships(rel_path, module, layout, cfg, decls) {
        return Some(shipped);
    }
    let is_read = !matches!(layout.distribution, Distribution::Unread(_));
    let mut by_default = names_import_package(cfg, module.split('.').next().unwrap_or(module));
    // The project's own src layout: its roots sit at the project root.
    if !workspace && !layout.source_roots.is_empty() {
        let below = |root: &String| {
            rel_path
                .strip_prefix(root.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        };
        if !layout.source_roots.iter().any(below) {
            return Some(false);
        }
        // Without settings, setuptools finds all there, and Hatch, uv and Flit one package.
        let one_package = is_read && cfg.build.as_ref().is_some_and(|b| !b.setuptools);
        by_default |= !one_package;
    }
    // A build heki does not read may ship more than the settings name.
    (named_by_settings(rel_path, module, cfg))
        .filter(|named| *named || is_read)
        .unwrap_or(by_default)
        .then_some(true)
}

/// Whether the module `module` is in a package the build backend's settings name
/// ([`heki_env::Declared::packages`]), spelled as they spell it. setuptools ships no package below
/// one it is given that it is not given too; a test module there is in the package's tree all the
/// same. `None` when the settings list neither packages nor modules.
fn named_by_settings(rel_path: &str, module: &str, cfg: &HekiConfig) -> Option<bool> {
    let declared = cfg.declared.as_ref().filter(|d| d.lists_modules)?;
    let whole = cfg.build.as_ref().is_some_and(|build| build.setuptools)
        && !is_test_module(rel_path, &cfg.test_files);
    // The package whose directory holds the file; none for a module at the top level.
    let holder = match module.rsplit_once('.') {
        _ if file_stem(rel_path) == "__init__" => module,
        Some((package, _)) => package,
        None => "",
    };
    let named = declared.packages.iter().any(|package| {
        let below = module.strip_prefix(package.as_str()).filter(|_| !whole);
        holder == package || below.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    });
    Some(named || declared.py_modules.contains(module))
}

/// Whether setuptools ships the file `rel_path` of the module `module` by the project's
/// `[tool.setuptools]` settings ([`heki_env::Declared::shipped_name`]): in a package
/// `packages.find` finds, or as one of the `py-modules`. `None` when heki cannot tell from
/// them: the project has neither setting, the file is no `py-modules` entry in a project without
/// `packages.find`, or setuptools installs the file under another name than heki gives it (a
/// `where` directory that is no source root), where heki's module names are not the installed
/// ones.
fn setuptools_ships(
    rel_path: &str,
    module: &str,
    layout: &ModuleLayout,
    cfg: &HekiConfig,
    decls: &ProjectDecls,
) -> Option<bool> {
    let declared = cfg.declared.as_ref()?;
    // A directory holds an `__init__.py` when the module heki names after it is a package.
    let holds_init = |dir: &str| {
        let init = Path::new(dir).join("__init__.py");
        (layout.module_name(&init))
            .is_some_and(|(name, _)| decls.module(&name).is_some_and(|m| m.is_package))
    };
    match declared.shipped_name(rel_path, &holds_init) {
        Some(installed) => (installed == module).then_some(true),
        None => declared.packages_find.as_ref().map(|_| false),
    }
}

/// Whether the project names the top-level module `top` as its import package: named like the
/// project (normalized), or a package the build backend's settings name.
pub fn names_import_package(cfg: &HekiConfig, top: &str) -> bool {
    let is = |name: &String| normalize_distribution(name) == normalize_distribution(top);
    cfg.project_name.as_ref().is_some_and(is)
        || (cfg.declared.iter()).any(|declared| declared.packages.contains(top))
}

/// The module name the file `rel_path` (POSIX, relative to the project root) is installed under:
/// the one setuptools ships it by ([`heki_env::Declared::shipped_name`]), else its path from the
/// outermost directories that spell a package the build backend's settings name
/// ([`heki_env::Declared::packages`], `package_dirs`), or the project's name where no setting
/// names a package.
/// `None` when none does. Below another directory only a regular package counts (`holds_init`
/// tells whether a project-relative directory holds an `__init__.py`): a folder there may have
/// the name of the project by chance.
pub fn installed_name(
    cfg: &HekiConfig,
    rel_path: &str,
    holds_init: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let declared = cfg.declared.as_ref();
    let shipped = declared.and_then(|d| d.shipped_name(rel_path, holds_init));
    if shipped.is_some() {
        return shipped;
    }
    let named = declared.into_iter();
    let named = named.flat_map(|d| d.packages.iter().chain(d.package_dirs.keys()));
    let mut packages: Vec<&String> = named.filter(|package| !package.is_empty()).collect();
    // The settings spell the package as it is, and the project's name only up to its normal form.
    let inferred = packages.is_empty() && declared.is_none_or(|d| d.packages_find.is_none());
    if inferred {
        packages.extend(&cfg.project_name);
    }
    let parts: Vec<&str> = rel_path.split('/').collect();
    let directories = &parts[..parts.len() - 1];
    let is_package = |start: usize| {
        packages.iter().any(|package| {
            let end = start + package.split('.').count();
            let placed = declared.and_then(|d| d.directory_of(package));
            directories.get(start..end).is_some_and(|spelled| {
                let place = directories[..end].join("/");
                let is = |a: &str, b: &str| {
                    a == b || inferred && normalize_distribution(a) == normalize_distribution(b)
                };
                is(&spelled.join("."), package)
                    && placed.is_none_or(|dir| is(&dir, &place))
                    && (start == 0 || holds_init(&place))
            })
        })
    };
    let start = (0..directories.len()).find(|start| is_package(*start))?;
    module_name_for_path(Path::new(&parts[start..].join("/"))).map(|(name, _)| name)
}

/// Under a `test/` or `tests/` directory, or a `test_*.py` or `*_test.py` file.
fn in_test_location(rel_path: &str) -> bool {
    let in_tests = rel_path
        .rsplit_once('/')
        .is_some_and(|(dirs, _)| dirs.split('/').any(|c| c == "tests" || c == "test"));
    let stem = file_stem(rel_path);
    in_tests || stem.starts_with("test_") || stem.ends_with("_test")
}

/// The directories that hold another project's code copied in (`pkg/_vendor/`,
/// `third_party/`): the project does not write it.
const VENDORED_DIRECTORIES: [&str; 7] = [
    "_vendor",
    "vendor",
    "_vendored",
    "vendored",
    "third_party",
    "_third_party",
    "thirdparty",
];

/// The directories that hold examples and documentation code (`examples/`, `docs/conf.py`):
/// code shown to the package's users, not code they run through it.
const SAMPLE_DIRECTORIES: [&str; 11] = [
    "examples",
    "example",
    "samples",
    "sample",
    "demos",
    "demo",
    "docs",
    "doc",
    "docs_src",
    "tutorials",
    "tutorial",
];

/// The top-level names of scripts and settings beside the program.
const TOOLING: [&str; 18] = [
    "scripts",
    "script",
    "tools",
    "benchmarks",
    "benchmark",
    "bench",
    "setup",
    "conftest",
    "fuzz",
    "fuzzers",
    "release",
    "ci",
    "docker",
    "contrib_docs",
    "bin",
    "dev",
    "evals",
    "testing_utils",
];

/// Below a directory of vendored code ([`VENDORED_DIRECTORIES`]).
pub fn is_vendored(rel_path: &str) -> bool {
    in_directory(rel_path, &VENDORED_DIRECTORIES)
}

/// Below a directory of examples or documentation code ([`SAMPLE_DIRECTORIES`]).
pub fn is_sample(rel_path: &str) -> bool {
    in_directory(rel_path, &SAMPLE_DIRECTORIES)
}

/// Whether the module `module`, which the distribution installs as `installed`
/// ([`installed_name`]), is a script or a setting beside the program, by its top-level name
/// ([`TOOLING`]). A package the distribution ships under that name is the program.
pub fn is_tooling(module: &str, installed: Option<&str>) -> bool {
    let top = module.split('.').next().unwrap_or(module);
    TOOLING.contains(&top) && installed != Some(module)
}

/// Whether `f` is code of a database migration, whose loops over rows run once per database: its
/// file is below a directory `migrations` or `alembic`, or it is a step by its name, or a scope
/// in one (a generator expression).
pub fn is_migration(input: &ModuleInput<'_>, f: &IrFunction) -> bool {
    let step = |f: &IrFunction| f.name == "upgrade" || f.name == "downgrade";
    in_directory(&input.rel_path, &["migrations", "alembic"])
        || step(f)
        || input.ir.enclosing_functions(f).any(step)
}

/// Whether a directory of `rel_path` is named one of `names`.
fn in_directory(rel_path: &str, names: &[&str]) -> bool {
    rel_path
        .rsplit_once('/')
        .is_some_and(|(dirs, _)| dirs.split('/').any(|c| names.contains(&c)))
}

/// The file name of `rel_path` without `.py`.
fn file_stem(rel_path: &str) -> &str {
    let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
    file.strip_suffix(".py").unwrap_or(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::ModuleDecls;
    use heki_env::{Declared, PackagesFind};

    #[test]
    fn test_modules() {
        for (path, module) in [
            ("app/views.py", false),
            ("src/test/api.py", true),
            ("evals/web/test_flows.py", true),
            ("app/testing.py", false),
            ("app/contest/views.py", false),
            ("pkg/core.py", false),
            ("tests/test_core.py", true),
            ("tests/helpers.py", true),
            ("pkg/test/data.py", true),
            ("pkg/test_core.py", true),
            ("pkg/core_test.py", true),
            ("conftest.py", true),
            ("pkg/conftest.py", true),
            ("tests/conftest.py", true),
            ("conftest_utils.py", false),
            ("pkg/my_conftest.py", false),
            ("tests.py", true),
            ("app/tests.py", true),
            ("app/contests.py", false),
            ("app/tests_utils.py", false),
            ("testing/core.py", false),
        ] {
            let none = TestFiles::default();
            assert_eq!(is_test_module(path, &none), module, "{path}");
        }
    }

    #[test]
    fn package_development_and_open_code() {
        let layout = |roots: &[&str], members: &[&str]| ModuleLayout {
            source_roots: roots.iter().map(|r| (*r).to_owned()).collect(),
            member_packages: members.iter().map(|r| (*r).to_owned()).collect(),
            root_package: None,
            build_script: false,
            ..ModuleLayout::default()
        };
        let cfg = HekiConfig {
            project_name: Some("Acme-Core".to_owned()),
            declared: Some(Declared {
                packages: ["acme", "acme_core"].map(str::to_owned).into(),
                lists_modules: true,
                ..Declared::default()
            }),
            ..HekiConfig::default()
        };
        let src = layout(&["src"], &[]);
        let flat = layout(&[], &[]);
        let workspace = layout(&["src", "packages/b/src"], &[]);
        let none = ProjectDecls::default();
        for (path, module, layout, kind) in [
            ("src/acme/io.py", "acme.io", &src, CodeKind::Package),
            (
                "src/acme/tests/test_io.py",
                "acme.tests.test_io",
                &src,
                CodeKind::PackageTest,
            ),
            (
                "tests/test_io.py",
                "tests.test_io",
                &src,
                CodeKind::Development,
            ),
            (
                "acme_core/test_io.py",
                "acme_core.test_io",
                &flat,
                CodeKind::PackageTest,
            ),
            (
                "scripts/release.py",
                "scripts.release",
                &src,
                CodeKind::Development,
            ),
            ("srcx/tool.py", "srcx.tool", &src, CodeKind::Development),
            ("acme_core/io.py", "acme_core.io", &flat, CodeKind::Package),
            ("acme/run.py", "acme.run", &flat, CodeKind::Package),
            ("other/run.py", "other.run", &flat, CodeKind::Open),
            ("conftest.py", "conftest", &flat, CodeKind::Development),
            ("tools/run.py", "tools.run", &workspace, CodeKind::Open),
        ] {
            // Asked for every module at once: a check that reads each declaration is made again at
            // every edit.
            let (found, reads) = none.record(|| code_kind(path, module, layout, &cfg, &none));
            assert_eq!(found, kind, "{path}");
            assert!(reads.is_empty(), "{path}");
        }
        assert_eq!(
            code_kind(
                "acme/io.py",
                "acme.io",
                &flat,
                &HekiConfig::default(),
                &none
            ),
            CodeKind::Open
        );
        // A `setup.py` may ship anything outside the trees heki knows.
        let scripted = |layout: &ModuleLayout| ModuleLayout {
            build_script: true,
            ..layout.clone()
        };
        for (path, module, layout, kind) in [
            ("src/acme/io.py", "acme.io", &src, CodeKind::Package),
            ("tests/test_io.py", "tests.test_io", &src, CodeKind::Open),
            (
                "scripts/release.py",
                "scripts.release",
                &src,
                CodeKind::Open,
            ),
            ("acme_core/io.py", "acme_core.io", &flat, CodeKind::Package),
            ("tests/helpers.py", "tests.helpers", &flat, CodeKind::Open),
        ] {
            assert_eq!(
                code_kind(path, module, &scripted(layout), &cfg, &none),
                kind,
                "{path}"
            );
        }
        assert_eq!(CodeKind::Development.as_str(), "development");
        assert_eq!(CodeKind::PackageTest.as_str(), "package test");
    }

    /// `[tool.setuptools.packages.find]` decides which files ship, before the source roots and
    /// the names: its `where` directories, `include` and `exclude` over dotted names, and
    /// `namespaces = false`, which ships a directory only with an `__init__.py`. `py-modules`
    /// ship their files, below the one `where` directory.
    #[test]
    fn setuptools_settings_decide_the_shipped_files() {
        let flat = ModuleLayout::default();
        let src = ModuleLayout {
            source_roots: vec!["src".to_owned()],
            ..ModuleLayout::default()
        };
        let packages = ["acme", "tests", "acme.sub"].map(|name| ModuleDecls {
            module_name: name.to_owned(),
            is_package: true,
            ..ModuleDecls::default()
        });
        let decls = ProjectDecls::new(packages);
        let strings = |items: &[&str]| -> Vec<String> {
            items.iter().map(|item| (*item).to_owned()).collect()
        };
        let find = |search: &[&str], include: &[&str], exclude: &[&str], namespaces: bool| {
            Some(PackagesFind {
                search: strings(search),
                include: strings(include),
                exclude: strings(exclude),
                namespaces,
            })
        };
        let kinds = |packages_find: Option<PackagesFind>,
                     py_modules: &[&str],
                     layout: &ModuleLayout,
                     paths: &[&str]|
         -> Vec<CodeKind> {
            let cfg = HekiConfig {
                project_name: Some("acme".to_owned()),
                declared: Some(Declared {
                    packages_find,
                    py_modules: strings(py_modules).into_iter().collect(),
                    lists_modules: !py_modules.is_empty(),
                    ..Declared::default()
                }),
                ..HekiConfig::default()
            };
            (paths.iter())
                .map(|path| {
                    let (module, _) = layout.module_name(Path::new(path)).unwrap();
                    code_kind(path, &module, layout, &cfg, &decls)
                })
                .collect()
        };
        use CodeKind::{Development, Open, Package, PackageTest};
        let flat_files = [
            "acme/io.py",
            "tests/helpers.py",
            "scripts/run.py",
            "tool.py",
        ];
        for (packages_find, py_modules, expected) in [
            (None, &[][..], [Package, Development, Open, Open]),
            (
                find(&["."], &["*"], &[], true),
                &[],
                [Package, PackageTest, Package, Development],
            ),
            (
                find(&["."], &["acme*", "scripts*"], &[], true),
                &[],
                [Package, Development, Package, Development],
            ),
            (
                find(&["."], &["*"], &["tests"], true),
                &[],
                [Package, Development, Package, Development],
            ),
            (
                find(&["."], &["*"], &[], false),
                &[],
                [Package, PackageTest, Development, Development],
            ),
            (
                find(&["."], &["acme"], &[], true),
                &[],
                [Package, Development, Development, Development],
            ),
            (None, &["tool"], [Open, Development, Open, Package]),
        ] {
            let found = kinds(packages_find.clone(), py_modules, &flat, &flat_files);
            assert_eq!(found, expected, "{packages_find:?} {py_modules:?}");
        }
        // `include` matches whole names: `acme` leaves out its subpackage. A directory with a
        // `.` in its name is no package, and neither is any directory below it.
        assert_eq!(
            kinds(
                find(&["."], &["acme"], &[], true),
                &[],
                &flat,
                &["acme/sub/x.py"]
            ),
            [Development]
        );
        let hidden = ["acme/.hidden/x.py", "acme/.hidden/deep/y.py"];
        assert_eq!(
            kinds(find(&["."], &["*"], &[], true), &[], &flat, &hidden),
            [Development, Development]
        );
        let src_files = ["src/acme/io.py", "src/tool.py", "tests/helpers.py"];
        for (packages_find, py_modules, expected) in [
            (
                find(&["src"], &["*"], &[], true),
                &[][..],
                [Package, Development, Development],
            ),
            (
                find(&["src"], &["*"], &[], true),
                &["tool"],
                [Package, Package, Development],
            ),
            (
                find(&["src", "."], &["*"], &[], true),
                &[],
                [Package, Package, PackageTest],
            ),
        ] {
            let found = kinds(packages_find.clone(), py_modules, &src, &src_files);
            assert_eq!(found, expected, "{packages_find:?} {py_modules:?}");
        }
        // Below a `where` directory that is no source root, setuptools installs a module under
        // another name than heki gives it, and heki cannot tell: open.
        assert_eq!(
            kinds(
                find(&["lib"], &["*"], &[], true),
                &[],
                &flat,
                &["lib/acme/io.py", "tests/helpers.py"]
            ),
            [Open, Development]
        );
        // A workspace member is no file of the root's build.
        let workspace = ModuleLayout {
            source_roots: vec!["src".to_owned(), "packages/b/src".to_owned()],
            ..ModuleLayout::default()
        };
        let member = ["packages/b/src/beta/io.py"];
        assert_eq!(
            kinds(find(&["src"], &["*"], &[], true), &[], &workspace, &member),
            [Open]
        );
    }

    #[test]
    fn vendored_and_sample_directories() {
        for (path, vendored, sample) in [
            ("pkg/_vendor/dbf/header.py", true, false),
            ("third_party/lib.py", true, false),
            ("vendor.py", false, false),
            ("examples/basic.py", false, true),
            ("docs/conf.py", false, true),
            ("docs_src/first_steps/tutorial001.py", false, true),
            ("pkg/tutorials/start.py", false, true),
            ("pkg/docs.py", false, false),
            ("pkg/core.py", false, false),
        ] {
            assert_eq!(is_vendored(path), vendored, "{path}");
            assert_eq!(is_sample(path), sample, "{path}");
        }
    }

    /// The settings that name packages are the answer; the project's name is one without them.
    #[test]
    fn a_file_is_installed_under_the_name_the_settings_give() {
        let cfg = |packages: &[&str]| HekiConfig {
            project_name: Some("Tools".to_owned()),
            declared: Some(Declared {
                packages: packages.iter().map(|p| (*p).to_owned()).collect(),
                ..Declared::default()
            }),
            ..HekiConfig::default()
        };
        let regular = |dir: &str| dir != "lib/plain/tools";
        for (path, packages, installed) in [
            ("tools/run.py", &[][..], Some("tools.run")),
            ("lib/tools/run.py", &[], Some("tools.run")),
            ("lib/plain/tools/run.py", &[], None),
            ("tools.py", &[], None),
            ("tools/run.py", &["acme"], None),
            ("lib/acme/tools/run.py", &["acme"], Some("acme.tools.run")),
            ("src/acme/io/__init__.py", &["acme.io"], Some("acme.io")),
            ("src/acme/db.py", &["acme.io"], None),
            // The settings spell a package as it is.
            ("Tools/run.py", &["tools"], None),
        ] {
            let found = installed_name(&cfg(packages), path, &regular);
            assert_eq!(found.as_deref(), installed, "{path} {packages:?}");
        }
        assert_eq!(
            installed_name(&HekiConfig::default(), "a/b.py", &regular),
            None
        );
        for (top, named) in [("tools", true), ("acme", true), ("Acme", false)] {
            assert_eq!(names_import_package(&cfg(&["acme"]), top), named, "{top}");
        }
    }

    #[test]
    fn tooling_is_no_package_the_project_builds() {
        for (module, installed, tooling) in [
            ("scripts.release", None, true),
            ("setup", None, true),
            ("acme.scripts.run", None, false),
            ("tools.run", Some("tools.run"), false),
            ("tools.acme.run", Some("acme.run"), true),
        ] {
            assert_eq!(is_tooling(module, installed), tooling, "{module}");
        }
    }
}
