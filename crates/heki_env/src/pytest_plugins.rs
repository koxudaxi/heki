//! The installed plugins pytest loads by their `pytest11` entry points, by the rules of pytest 9
//! (`Config.parse`, `PytestPluginManager.consider_pluginarg`) and pluggy
//! (`PluginManager.load_setuptools_entrypoints`). For a tool that knows the environment tests run
//! in: heki's own checks read the project's settings alone ([`pytest_discovery_open`]).

use crate::environment::{EntryPoint, Root, entry_points_of_all};
use crate::pytest_discovery_open;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::Path;

/// The global of a test module, a `conftest.py` or a plugin that names more plugins to load: a
/// list or tuple of module names, or one string ([`plugin_names`]).
pub const PLUGINS_GLOBAL: &str = "pytest_plugins";

/// The modules a string in the place of a list names ([`PLUGINS_GLOBAL`]).
pub fn plugin_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').filter(|name| !name.is_empty())
}

/// The methods of pytest's `monkeypatch` and of pytest-mock's `mocker` whose first argument may be
/// the dotted name of the attribute they replace. `mocker.patch` has `dict` and `multiple` too, as
/// that of `unittest.mock`.
pub const PATCH_METHODS: [&str; 3] = ["delattr", "patch", "setattr"];

/// What pytest has registered when it comes to the installed plugins: `default_plugins` of
/// `_pytest/config/__init__.py`, the same in pytest 9.0 to 9.2, and its configuration.
const REGISTERED: [&str; 31] = [
    "mark",
    "main",
    "runner",
    "fixtures",
    "helpconfig",
    "python",
    "terminal",
    "debugging",
    "unittest",
    "capture",
    "skipping",
    "legacypath",
    "tmpdir",
    "monkeypatch",
    "recwarn",
    "pastebin",
    "assertion",
    "junitxml",
    "doctest",
    "cacheprovider",
    "setuponly",
    "setupplan",
    "stepwise",
    "unraisableexception",
    "threadexception",
    "warnings",
    "logging",
    "reports",
    "faulthandler",
    "subtests",
    "pytestconfig",
];

/// The plugins pytest took over, which it never registers (`DEPRECATED_EXTERNAL_PLUGINS` of
/// `_pytest/deprecated.py`).
const MERGED: [&str; 4] = [
    "pytest_catchlog",
    "pytest_capturelog",
    "pytest_faulthandler",
    "pytest_subtests",
];

/// The `pytest11` entry points of all distributions in `roots`, in the order of
/// [`crate::environment::entry_points`]. Unlike there, a distribution counts in each root: pluggy
/// goes over all of them, so that one in a later root can add what the first one does not have.
pub fn pytest_entry_points(roots: &[Root]) -> Vec<EntryPoint> {
    entry_points_of_all(roots, "pytest11")
}

/// The entry points in `installed` ([`pytest_entry_points`]) that pytest loads when it runs with
/// `options` and with `disable_autoload` as the value of `PYTEST_DISABLE_PLUGIN_AUTOLOAD`.
///
/// `options` are the arguments in the order pytest reads them: those of `addopts`, then those of
/// the command line. The process environment is not read, neither for the variable nor for
/// `PYTEST_ADDOPTS`. pytest loads
///
/// - every entry point, unless the variable has a value (any but the empty one, also `0`) or
///   `--disable-plugin-autoload` is there, before a `--`;
/// - the entry points `-p NAME` names, in any case, and also behind a `--`;
/// - none that `-p no:NAME` names, by its name or by the name with `pytest_` before it, and with
///   `cacheprovider` neither `stepwise`. A later `-p NAME` allows both names again.
///
/// Of two entry points with one name pytest loads the first, and none with the name of a plugin of
/// its own, unless that one is blocked and then named. A plugin that is no installed entry point is
/// not in the answer: a module `-p` names, `PYTEST_PLUGINS`, and `pytest_plugins` of a
/// `conftest.py`. Options pytest refuses (`-p no:main`, a name that is nowhere) are not told.
pub fn loaded_pytest_plugins<'e>(
    installed: &'e [EntryPoint],
    options: &[String],
    disable_autoload: Option<&OsStr>,
) -> Vec<&'e EntryPoint> {
    let mut plugins = Plugins {
        installed,
        registered: REGISTERED.map(|name| (name.to_owned(), None)).into(),
        blocked: BTreeSet::new(),
    };
    let mut before_paths = options.iter().take_while(|option| *option != "--");
    let autoload = disable_autoload.is_none_or(OsStr::is_empty)
        && !before_paths.any(|option| option == "--disable-plugin-autoload");
    let mut options = options.iter();
    while let Some(option) = options.next() {
        let argument = match option.strip_prefix("-p") {
            Some("") => options.next().map(String::as_str),
            attached => attached,
        };
        if let Some(argument) = argument {
            plugins.consider(argument.trim());
        }
    }
    if autoload {
        for point in installed {
            plugins.register(&point.name);
        }
    }
    let loaded = |point: &&EntryPoint| {
        let registered = plugins.registered.get(&point.name).copied().flatten();
        registered.is_some_and(|loaded| std::ptr::eq(loaded, *point))
    };
    installed.iter().filter(loaded).collect()
}

/// The plugins of a run by their names.
struct Plugins<'e> {
    installed: &'e [EntryPoint],
    /// The entry point of each registered name, `None` for a plugin that is none.
    registered: BTreeMap<String, Option<&'e EntryPoint>>,
    blocked: BTreeSet<String>,
}

impl Plugins<'_> {
    /// Take the `argument` of a `-p`.
    fn consider(&mut self, argument: &str) {
        let name = argument.strip_prefix("no:").unwrap_or(argument);
        let mut names = vec![name.to_owned()];
        if !name.starts_with("pytest_") {
            names.push(format!("pytest_{name}"));
        }
        if name == argument {
            self.blocked.retain(|blocked| !names.contains(blocked));
            self.register(name);
            return;
        }
        if name == "cacheprovider" {
            names.extend(["stepwise", "pytest_stepwise"].map(str::to_owned));
        }
        self.registered.retain(|name, _| !names.contains(name));
        self.blocked.extend(names);
    }

    /// Register the first installed plugin with the `name`, unless it is taken or blocked.
    fn register(&mut self, name: &str) {
        if !self.blocked.contains(name) && !self.registered.contains_key(name) {
            let named = |point: &&EntryPoint| point.name == name && !MERGED.contains(&name);
            let point = self.installed.iter().find(named);
            self.registered.insert(name.to_owned(), point);
        }
    }
}

/// [`pytest_discovery_open`] in an environment: the settings at `root` change default discovery
/// or load plugins, or pytest loads an installed one ([`loaded_pytest_plugins`]). Which hooks and
/// fixtures an installed plugin has is not looked at: most change no discovery.
pub fn pytest_discovery_open_in(
    root: &Path,
    installed: &[EntryPoint],
    options: &[String],
    disable_autoload: Option<&OsStr>,
) -> bool {
    pytest_discovery_open(root)
        || !loaded_pytest_plugins(installed, options, disable_autoload).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(names: &[&str]) -> Vec<EntryPoint> {
        let point = |name: &&str| EntryPoint {
            distribution: format!("pytest-{name}"),
            name: (*name).to_owned(),
            module: format!("{name}.plugin"),
            object: None,
        };
        names.iter().map(point).collect()
    }

    #[test]
    fn plugins_pytest_loads() {
        let all = "cov xdist pytest_foo";
        let cases = [
            ("", None, all),
            ("", Some(""), all),
            ("", Some("1"), ""),
            ("", Some("0"), ""),
            ("-q --disable-plugin-autoload", None, ""),
            ("--disable-plugin-autoload -p xdist", None, "xdist"),
            ("-pxdist -p other.module", Some("1"), "xdist"),
            ("-p no:xdist", None, "cov pytest_foo"),
            ("-pno:foo", None, "cov xdist"),
            ("-p no:pytest_foo", None, "cov xdist"),
            ("-p no:pytest_cov", None, all),
            ("-p no:xdist -p xdist", None, all),
            ("-p no:foo -p foo", None, all),
            ("-p xdist -p no:xdist", Some("1"), ""),
            ("-p", None, all),
            ("--pdb -k no:cov", None, all),
            // Blocking a name takes back the request for it.
            ("-p pytest_foo -p no:foo -p foo", Some("1"), ""),
            ("-p xdist -- --disable-plugin-autoload", None, all),
            ("-- -p no:xdist", None, "cov pytest_foo"),
        ];
        for (options, variable, expected) in cases {
            let points = installed(&["cov", "xdist", "pytest_foo"]);
            let words: Vec<String> = options.split_whitespace().map(str::to_owned).collect();
            let loaded = loaded_pytest_plugins(&points, &words, variable.map(OsStr::new));
            let names: Vec<&str> = loaded.iter().map(|p| p.name.as_str()).collect();
            let expected: Vec<&str> = expected.split_whitespace().collect();
            assert_eq!(names, expected, "{options:?} {variable:?}");
        }
    }

    #[test]
    fn an_entry_point_name_is_loaded_once() {
        let mut points = installed(&["cov", "cov"]);
        points[1].distribution = "other".to_owned();
        let loaded = loaded_pytest_plugins(&points, &["-p".into(), " cov ".into()], None);
        assert_eq!(loaded, [&points[0]]);
    }

    #[test]
    fn a_name_pytest_has_itself_is_taken() {
        let points = installed(&["logging", "stepwise", "pytest_stepwise", "pytest_catchlog"]);
        let cases: [(&str, &[&str]); 5] = [
            ("", &["pytest_stepwise"]),
            ("-p logging -p pytest_catchlog", &["pytest_stepwise"]),
            ("-p no:logging", &["pytest_stepwise"]),
            ("-p no:logging -p logging", &["logging", "pytest_stepwise"]),
            ("-p no:cacheprovider", &[]),
        ];
        for (options, expected) in cases {
            let words: Vec<String> = options.split_whitespace().map(str::to_owned).collect();
            let loaded = loaded_pytest_plugins(&points, &words, None);
            let names: Vec<&str> = loaded.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, expected, "{options:?}");
        }
    }

    #[test]
    fn an_installed_plugin_opens_discovery() {
        let nowhere = std::env::temp_dir().join("heki_no_such_project");
        let open = |points: &[EntryPoint], options: &[String]| {
            pytest_discovery_open_in(&nowhere, points, options, None)
        };
        let points = installed(&["xdist"]);
        assert!(open(&points, &[]));
        assert!(!open(&points, &["-pno:xdist".to_owned()]));
        assert!(!open(&[], &[]));
    }
}
