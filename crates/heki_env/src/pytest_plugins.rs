//! The installed plugins pytest loads by their `pytest11` entry points, by the rules of pytest 9
//! (`Config._preparse`, `PytestPluginManager.consider_pluginarg`). For a tool that knows the
//! environment tests run in: heki's own checks read the project's settings alone
//! ([`pytest_discovery_open`]).

use crate::environment::EntryPoint;
use crate::pytest_discovery_open;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;

/// The entry points of the group `pytest11` in `installed`
/// ([`crate::environment::entry_points`]) that pytest loads when it runs with `options` and with
/// `disable_autoload` as the value of `PYTEST_DISABLE_PLUGIN_AUTOLOAD`.
///
/// `options` are the arguments in the order pytest reads them: those of `addopts`, then those of
/// the command line. The process environment is not read, neither for the variable nor for
/// `PYTEST_ADDOPTS`. pytest loads
///
/// - every entry point, unless the variable has a value (any but the empty one, also `0`) or
///   `--disable-plugin-autoload` is there;
/// - the entry points `-p NAME` names, in any case;
/// - none that `-p no:NAME` names, by its name or by the name with `pytest_` before it. The last
///   `-p` for a name decides.
///
/// Of two entry points with one name pytest loads the first. A plugin that is no installed entry
/// point is not in the answer: a module `-p` names, `PYTEST_PLUGINS`, and `pytest_plugins` of a
/// `conftest.py`.
pub fn loaded_pytest_plugins<'e>(
    installed: &'e [EntryPoint],
    options: &[String],
    disable_autoload: Option<&OsStr>,
) -> Vec<&'e EntryPoint> {
    let mut blocked: BTreeSet<String> = BTreeSet::new();
    let mut named: BTreeSet<&str> = BTreeSet::new();
    let mut options = options.iter();
    let mut autoload = disable_autoload.is_none_or(OsStr::is_empty);
    while let Some(option) = options.next() {
        autoload &= option != "--disable-plugin-autoload";
        let argument = match option.strip_prefix("-p") {
            Some("") => options.next().map(String::as_str),
            attached => attached,
        };
        let Some(argument) = argument.map(str::trim) else {
            continue;
        };
        let name = argument.strip_prefix("no:").unwrap_or(argument);
        let both = [name.to_owned(), format!("pytest_{name}")];
        let names = both
            .into_iter()
            .take(if name.starts_with("pytest_") { 1 } else { 2 });
        if name == argument {
            names.for_each(|name| _ = blocked.remove(&name));
            named.insert(name);
        } else {
            blocked.extend(names);
        }
    }
    let mut loaded: BTreeSet<&str> = BTreeSet::new();
    (installed.iter())
        .filter(|point| autoload || named.contains(point.name.as_str()))
        .filter(|point| !blocked.contains(&point.name))
        .filter(|point| loaded.insert(&point.name))
        .collect()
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
