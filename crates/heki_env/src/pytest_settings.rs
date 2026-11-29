//! The pytest settings in a project's files that decide which functions pytest calls with
//! fixtures (assumption R9: pytest runs with the configuration in the project's files; options
//! from the command line and the environment are not read).

use std::path::Path;

/// The files pytest reads its settings from at the project root, with the section that holds
/// them in each ini file (`pyproject.toml` is read as TOML).
pub const PYTEST_SETTINGS_FILES: &[(&str, &str)] = &[
    ("pytest.ini", "pytest"),
    (".pytest.ini", "pytest"),
    ("tox.ini", "pytest"),
    ("setup.cfg", "tool:pytest"),
];

/// The settings that change default discovery.
const DISCOVERY_KEYS: &[&str] = &["python_files", "python_classes", "python_functions"];

/// Whether a pytest settings file at `root` changes default discovery or loads plugins
/// (`python_files`, `python_classes`, `python_functions`, an `addopts` with `-p`), which heki
/// does not read. pytest uses the first file it finds; every one is read, so a file pytest
/// skips can only make heki tell less.
pub fn pytest_discovery_open(root: &Path) -> bool {
    let pyproject = std::fs::read_to_string(root.join("pyproject.toml")).ok();
    pyproject.is_some_and(|text| pyproject_open(&text))
        || PYTEST_SETTINGS_FILES.iter().any(|(file, section)| {
            std::fs::read_to_string(root.join(file)).is_ok_and(|text| ini_open(&text, section))
        })
}

/// `[tool.pytest.ini_options]` or `[tool.pytest]` (pytest 9) of a `pyproject.toml`.
fn pyproject_open(text: &str) -> bool {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return false;
    };
    let pytest = table.get("tool").and_then(|t| t.get("pytest"));
    let tables = [pytest.and_then(|p| p.get("ini_options")), pytest];
    tables.into_iter().flatten().any(|t| {
        DISCOVERY_KEYS.iter().any(|k| t.get(k).is_some())
            || t.get("addopts").is_some_and(|a| match a {
                toml::Value::String(s) => loads_plugin(s),
                toml::Value::Array(items) => {
                    items.iter().any(|i| i.as_str().is_some_and(loads_plugin))
                }
                _ => true,
            })
    })
}

/// The section `section` of an ini file: a key of [`DISCOVERY_KEYS`], or an `addopts` (with its
/// continuation lines) loading a plugin.
fn ini_open(text: &str, section: &str) -> bool {
    let mut inside = false;
    let mut addopts = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.trim() == section;
            addopts = false;
            continue;
        }
        if !inside || trimmed.starts_with(['#', ';']) || trimmed.is_empty() {
            continue;
        }
        let continued = line.starts_with([' ', '\t']);
        if continued && addopts {
            if loads_plugin(trimmed) {
                return true;
            }
            continue;
        }
        let key = trimmed.split(['=', ':']).next().unwrap_or("").trim();
        addopts = key == "addopts";
        if DISCOVERY_KEYS.contains(&key) || (addopts && loads_plugin(trimmed)) {
            return true;
        }
    }
    false
}

/// Whether pytest options load or disable a plugin: `-p name`, `-pname`, or `-p no:name` (a
/// disabled plugin of pytest's own takes its fixtures away).
fn loads_plugin(options: &str) -> bool {
    options
        .split_whitespace()
        .any(|o| o == "-p" || (o.starts_with("-p") && !o.starts_with("--")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_that_change_discovery() {
        assert!(pyproject_open(
            "[tool.pytest.ini_options]\npython_files = [\"check_*.py\"]\n"
        ));
        assert!(pyproject_open(
            "[tool.pytest]\naddopts = [\"-p\", \"xdist\"]\n"
        ));
        assert!(pyproject_open(
            "[tool.pytest.ini_options]\naddopts = \"-ra -pxdist\"\n"
        ));
        assert!(!pyproject_open(
            "[tool.pytest.ini_options]\naddopts = \"-ra --strict-markers\"\n"
        ));
        assert!(!pyproject_open("[project]\nname = \"a\"\n"));
        // An `addopts` that is no string or list of them may load anything.
        assert!(pyproject_open("[tool.pytest.ini_options]\naddopts = 1\n"));
        assert!(ini_open("[pytest]\npython_classes = Check\n", "pytest"));
        assert!(ini_open(
            "[pytest]\naddopts =\n    -ra\n    -p myplugin\n",
            "pytest"
        ));
        assert!(!ini_open(
            "[pytest]\naddopts = -ra\n[other]\npython_files = x\n",
            "pytest"
        ));
        assert!(ini_open(
            "[tool:pytest]\npython_functions = check\n",
            "tool:pytest"
        ));
        assert!(!ini_open(
            "[tool:pytest]\ntestpaths = tests\n",
            "tool:pytest"
        ));
    }
}
