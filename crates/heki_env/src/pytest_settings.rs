//! The settings pytest takes from a project's files ([`resolve_pytest_settings`]), and what heki
//! asks of them: which functions pytest calls with fixtures, and which files hold tests
//! (assumption R9: pytest runs with the configuration in the project's files; options from the
//! command line and the environment are not read, `PYTEST_ADDOPTS` among them).

mod testpaths;

use crate::{ini, settings_files};
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::path::{Path, PathBuf};
pub use testpaths::{Disk, ProjectFiles};

/// The files pytest reads its settings from at the project root, in the order it looks for them,
/// with the section that holds them (`pyproject.toml` is read as TOML: `[tool.pytest.ini_options]`,
/// or `[tool.pytest]` of pytest 9; `pytest.toml` and `.pytest.toml` of pytest 9 are TOML with a
/// `[pytest]` table).
pub const PYTEST_SETTINGS_FILES: &[(&str, &str)] = &[
    ("pytest.toml", "pytest"),
    (".pytest.toml", "pytest"),
    ("pytest.ini", "pytest"),
    (".pytest.ini", "pytest"),
    ("pyproject.toml", "tool.pytest"),
    ("tox.ini", "pytest"),
    ("setup.cfg", "tool:pytest"),
];

/// The settings that change default discovery.
const DISCOVERY_KEYS: &[&str] = &["python_files", "python_classes", "python_functions"];

/// How pytest reads the values of a settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PytestFormat {
    /// An ini file: every value is a string, taken apart by the type of its setting.
    Ini,
    /// `[tool.pytest.ini_options]`: as an ini file, but an array is already a list.
    IniOptions,
    /// `[tool.pytest]` or the `[pytest]` table of a TOML file, since pytest 9: a value has the
    /// type of its setting, so pytest refuses a string where it takes a list.
    Toml,
}

/// The value of one setting as its file holds it. The file does not say whether the setting is a
/// list of lines or of arguments: pytest and its plugins register that, so the reader of a value
/// chooses [`Self::linelist`] or [`Self::args`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PytestValue {
    /// A string: a value of an ini file (its lines joined by `\n`), of `-o`, or of TOML.
    Text(String),
    /// The strings of a TOML array. Elements of another type are left out.
    List(Vec<String>),
    /// A TOML boolean (`True` or `False`, as pytest writes it into an ini value), number or date.
    Scalar(String),
    /// A TOML table, which no setting of pytest takes.
    Table,
}

impl PytestValue {
    /// The value of a setting pytest registers as `linelist` (`filterwarnings`, `markers`, `env`
    /// of pytest-env): the lines of a string without the blank ones, spaces and quotes as they
    /// are, or the elements of an array.
    pub fn linelist(&self) -> Vec<String> {
        match self {
            Self::Text(text) | Self::Scalar(text) => (text.split('\n').map(str::trim))
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect(),
            Self::List(items) => items.clone(),
            Self::Table => Vec::new(),
        }
    }

    /// The value of a setting pytest registers as `args` or `paths` (`addopts`, `testpaths`,
    /// `python_files`, `pythonpath`): the words of a string ([`shell_words`]), or the elements of
    /// an array, which are not split. pytest reads `paths` from the folder of the settings file.
    pub fn args(&self) -> Vec<String> {
        match self {
            Self::Text(text) | Self::Scalar(text) => shell_words(text),
            Self::List(items) => items.clone(),
            Self::Table => Vec::new(),
        }
    }

    fn of_toml(value: &toml::Value) -> Self {
        match value {
            toml::Value::String(text) => Self::Text(text.clone()),
            toml::Value::Array(items) => Self::List(
                (items.iter())
                    .filter_map(|i| i.as_str().map(str::to_owned))
                    .collect(),
            ),
            toml::Value::Boolean(on) => Self::Scalar(if *on { "True" } else { "False" }.into()),
            toml::Value::Table(_) => Self::Table,
            number_or_date => Self::Scalar(number_or_date.to_string()),
        }
    }
}

/// The pytest section of one settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PytestSection {
    pub format: PytestFormat,
    /// Each setting with its value, also those pytest does not know.
    pub entries: Vec<(String, PytestValue)>,
}

/// The settings pytest takes from the files of a project ([`resolve_pytest_settings`]).
///
/// They do not say that pytest starts: it refuses files these are read from as far as they go (a
/// file that does not parse, a setting twice in an ini file, `[tool.pytest]` beside
/// `[tool.pytest.ini_options]`, a string for a list in [`PytestFormat::Toml`], an open quote in an
/// argument). A `conftest.py` or a plugin can change what pytest does whatever they say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PytestSettings {
    /// The folder pytest calls `rootdir` when no `--rootdir` names another: the one of the
    /// settings file. pytest reads `testpaths` only when it is started there.
    pub rootdir: PathBuf,
    /// The file pytest names as its `configfile`: the one the settings are from, the one `-c`
    /// names whether it is there or not, or a `pyproject.toml` without pytest settings where no
    /// other file has any.
    pub config_path: Option<PathBuf>,
    /// How the values of `config_path` are read, `None` where pytest finds no settings in it.
    pub format: Option<PytestFormat>,
    entries: Vec<(String, PytestValue)>,
}

/// A `-o` without a `=`, with which pytest does not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`-o` takes `option=value`, not `{0}`")]
pub struct MalformedOverride(pub String);

impl PytestSettings {
    /// The value of the setting `key`, `None` when it is not set. The name is taken as written:
    /// the older name of a setting (`xfail_strict` of `strict_xfail`) is another key.
    pub fn value(&self, key: &str) -> Option<&PytestValue> {
        (self.entries.iter())
            .find(|(k, _)| k == key)
            .map(|(_, value)| value)
    }

    /// The settings with the `option=value` texts of `-o` (`--override-ini`), which win over the
    /// file whatever its format: pytest reads each value as an ini file's, and the last one of a
    /// setting counts.
    ///
    /// `-o` inside `addopts` is not looked for. pytest 9.2 applies it, before those of the command
    /// line; 9.0 does not.
    pub fn with_overrides<S: AsRef<str>>(
        mut self,
        overrides: impl IntoIterator<Item = S>,
    ) -> Result<Self, MalformedOverride> {
        for text in overrides {
            let text = text.as_ref();
            let Some((key, value)) = text.split_once('=') else {
                return Err(MalformedOverride(text.to_owned()));
            };
            self.entries.retain(|(k, _)| k != key);
            let value = PytestValue::Text(value.to_owned());
            self.entries.push((key.to_owned(), value));
        }
        Ok(self)
    }

    fn args(&self, key: &str) -> Option<Vec<String>> {
        self.value(key).map(PytestValue::args)
    }

    fn lines(&self, key: &str) -> Vec<String> {
        self.value(key)
            .map(PytestValue::linelist)
            .unwrap_or_default()
    }

    /// The options pytest puts before those of its command line.
    pub fn addopts(&self) -> Vec<String> {
        self.args("addopts").unwrap_or_default()
    }

    /// The warning filters, one to a line, the last one that matches a warning deciding.
    pub fn filterwarnings(&self) -> Vec<String> {
        self.lines("filterwarnings")
    }

    /// The registered markers, one to a line (`slow: a test that takes long`). pytest and its
    /// plugins register more.
    pub fn markers(&self) -> Vec<String> {
        self.lines("markers")
    }

    /// The directory patterns pytest does not go into, `None` for its own (`*.egg`, `.*`,
    /// `_darcs`, `build`, `CVS`, `dist`, `node_modules`, `venv` and `{arch}` in pytest 9). It
    /// leaves out a virtual environment by its files as well.
    pub fn norecursedirs(&self) -> Option<Vec<String>> {
        self.args("norecursedirs")
    }

    /// The patterns of the files that hold tests, `None` for pytest's own (`test_*.py` and
    /// `*_test.py`).
    pub fn python_files(&self) -> Option<Vec<String>> {
        self.args("python_files")
    }

    /// The prefixes or patterns of test classes, `None` for pytest's own (`Test`).
    pub fn python_classes(&self) -> Option<Vec<String>> {
        self.args("python_classes")
    }

    /// The prefixes or patterns of test functions, `None` for pytest's own (`test`).
    pub fn python_functions(&self) -> Option<Vec<String>> {
        self.args("python_functions")
    }

    /// The paths and globs pytest starts at without arguments, as they are written. When none of
    /// them finds anything it searches the folder it is started in ([`TestFiles::of`]).
    pub fn testpaths(&self) -> Vec<String> {
        self.args("testpaths").unwrap_or_default()
    }

    /// Directories pytest adds to `sys.path`, relative to [`Self::rootdir`].
    pub fn pythonpath(&self) -> Vec<String> {
        self.args("pythonpath").unwrap_or_default()
    }

    /// Plugins listed in `required_plugins` that pytest checks before running.
    pub fn required_plugins(&self) -> Vec<String> {
        self.args("required_plugins").unwrap_or_default()
    }

    /// Fixtures listed in `usefixtures` that pytest requests on every collected test item.
    pub fn usefixtures(&self) -> Vec<String> {
        self.args("usefixtures").unwrap_or_default()
    }

    /// Whether `strict_xfail` (pytest 9) or `xfail_strict` is set, `None` when omitted.
    pub fn xfail_strict(&self) -> Option<bool> {
        self.bool_setting("strict_xfail")
            .or_else(|| self.bool_setting("xfail_strict"))
    }

    /// Whether `consider_namespace_packages` is set, `None` when omitted.
    pub fn consider_namespace_packages(&self) -> Option<bool> {
        self.bool_setting("consider_namespace_packages")
    }

    /// Effective directory patterns pytest skips during collection: [`Self::norecursedirs`], or
    /// pytest's built-in defaults (`*.egg`, `.*`, `_darcs`, `build`, `CVS`, `dist`,
    /// `node_modules`, `venv`, `{arch}`).
    pub fn effective_norecursedirs(&self) -> Vec<String> {
        self.norecursedirs().unwrap_or_else(|| {
            [
                "*.egg",
                ".*",
                "_darcs",
                "build",
                "CVS",
                "dist",
                "node_modules",
                "venv",
                "{arch}",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect()
        })
    }

    fn bool_setting(&self, key: &str) -> Option<bool> {
        let words = self.args(key)?;
        let [word] = words.as_slice() else {
            return None;
        };
        match word.to_ascii_lowercase().as_str() {
            "y" | "yes" | "t" | "true" | "on" | "1" => Some(true),
            "n" | "no" | "f" | "false" | "off" | "0" => Some(false),
            _ => None,
        }
    }
}

/// Resolve pytest settings starting at `start` and walking ancestor directories up to `ceiling`
/// (inclusive, or the filesystem root when `None`) until a directory holds a pytest configuration
/// section. Falls back to `resolve_pytest_settings(start, None)` when no ancestor holds one
/// (using the highest `pyproject.toml` without pytest settings when found, as pytest's rootdir
/// search does).
pub fn resolve_pytest_settings_upward(
    start: &Path,
    ceiling: Option<&Path>,
    explicit_config: Option<&Path>,
) -> PytestSettings {
    if explicit_config.is_some() {
        return resolve_pytest_settings(start, explicit_config);
    }
    let mut fallback_pyproject_dir = None;
    for dir in start.ancestors() {
        let resolved = resolve_pytest_settings(dir, None);
        if resolved.format.is_some() {
            return resolved;
        }
        if resolved.config_path.is_some() && fallback_pyproject_dir.is_none() {
            fallback_pyproject_dir = Some(resolved);
        }
        if ceiling.is_some_and(|top| dir == top) {
            break;
        }
    }
    fallback_pyproject_dir.unwrap_or_else(|| resolve_pytest_settings(start, None))
}

/// The settings pytest takes when it is started in `root`: those of `explicit_config`, the file
/// `-c` names (relative to `root`), or else of the first of [`PYTEST_SETTINGS_FILES`] in `root`
/// that has any, where a dedicated pytest file (`pytest.toml`, `.pytest.toml`, `pytest.ini`,
/// `.pytest.ini`) counts without them too.
///
/// pytest goes on in the folders above when `root` has no such file, and starts at the folder its
/// arguments share, not at the one it runs in: a caller names the folder to look in. The
/// environment is not read, so the options of `PYTEST_ADDOPTS` are not in `addopts`.
pub fn resolve_pytest_settings(root: &Path, explicit_config: Option<&Path>) -> PytestSettings {
    let explicit_config = explicit_config.map(|path| root.join(path));
    let (config_path, section) = match &explicit_config {
        Some(path) => {
            let text = settings_files::read(path).ok();
            let section = text.and_then(|text| section_of_named(path, &text));
            (explicit_config.clone(), section)
        }
        None => section_in_use(root),
    };
    let rootdir = (explicit_config.as_deref())
        .filter(|path| settings_files::is_file(path))
        .and_then(Path::parent);
    let (format, entries) = section.map(|s| (s.format, s.entries)).unzip();
    PytestSettings {
        rootdir: rootdir.unwrap_or(root).to_path_buf(),
        config_path,
        format,
        entries: entries.unwrap_or_default(),
    }
}

/// The settings file pytest finds in `root` without `-c`, with its section.
fn section_in_use(root: &Path) -> (Option<PathBuf>, Option<PytestSection>) {
    let mut without_settings = None;
    for (file, section) in PYTEST_SETTINGS_FILES {
        let path = root.join(file);
        let Ok(text) = settings_files::read(&path) else {
            continue;
        };
        let found = section_in(file, section, &text).or_else(|| empty_of_dedicated(file));
        if found.is_some() {
            return (Some(path), found);
        }
        if *file == "pyproject.toml" {
            without_settings = Some(path);
        }
    }
    (without_settings, None)
}

/// The settings of a file for pytest alone that has no section.
fn empty_of_dedicated(file: &str) -> Option<PytestSection> {
    let format = match file {
        "pytest.toml" | ".pytest.toml" => PytestFormat::Toml,
        "pytest.ini" | ".pytest.ini" => PytestFormat::Ini,
        _ => return None,
    };
    let entries = Vec::new();
    Some(PytestSection { format, entries })
}

/// The section of the file `-c` names: by its name for one of [`PYTEST_SETTINGS_FILES`], and by
/// its suffix for any other (in a `.toml` file, `[tool.pytest]` or `[pytest]`, the latter since
/// pytest 9.2). pytest refuses a file with another suffix.
fn section_of_named(path: &Path, text: &str) -> Option<PytestSection> {
    let name = path.file_name()?.to_str().unwrap_or_default();
    let known = PYTEST_SETTINGS_FILES.iter().find(|(file, _)| *file == name);
    if let Some((file, section)) = known {
        return section_in(file, section, text).or_else(|| empty_of_dedicated(file));
    }
    match path.extension()?.to_str()? {
        "ini" => ini_section(text, "pytest"),
        "cfg" => ini_section(text, "tool:pytest"),
        "toml" => pyproject_section(text).or_else(|| toml_section(text, "pytest")),
        _ => None,
    }
}

/// Whether a pytest settings file at `root` changes default discovery or loads plugins
/// (`python_files`, `python_classes`, `python_functions`, an `addopts` with `-p`), which heki
/// does not read for fixtures. pytest uses the first file it finds; every one is read, so a file
/// pytest skips can only make heki tell less.
pub fn pytest_discovery_open(root: &Path) -> bool {
    PYTEST_SETTINGS_FILES.iter().any(|(file, section)| {
        settings_files::read(&root.join(file))
            .ok()
            .and_then(|text| section_in(file, section, &text))
            .is_some_and(|section| discovery_open(&section))
    })
}

fn discovery_open(section: &PytestSection) -> bool {
    section.entries.iter().any(|(key, value)| {
        DISCOVERY_KEYS.contains(&key.as_str())
            || key == "addopts"
                && match value {
                    PytestValue::Text(_) | PytestValue::List(_) => {
                        value.args().iter().any(|o| loads_plugin(o))
                    }
                    PytestValue::Scalar(_) | PytestValue::Table => true,
                }
    })
}

/// Whether the settings file pytest uses at `root` turns off collecting the functions and
/// classes a test file imports (`collect_imported_tests = false`).
pub fn pytest_skips_imported_tests(root: &Path) -> bool {
    let settings = resolve_pytest_settings(root, None);
    settings
        .args("collect_imported_tests")
        .is_some_and(|words| {
            // pytest reads the value as a boolean (`_strtobool`).
            let falsy = ["n", "no", "f", "false", "off", "0"];
            matches!(&words[..], [word] if falsy.contains(&word.to_ascii_lowercase().as_str()))
        })
}

/// The pytest settings in `text`, the contents of `file`, one of [`PYTEST_SETTINGS_FILES`] with
/// its `section` (which a `pyproject.toml` does not need: it has one of two tables). `None` when
/// they are not there; that pytest takes a `pytest.ini` or `pytest.toml` anyway is
/// [`resolve_pytest_settings`]'s to say.
pub fn section_in(file: &str, section: &str, text: &str) -> Option<PytestSection> {
    if file == "pyproject.toml" {
        pyproject_section(text)
    } else if file.ends_with(".toml") {
        toml_section(text, section)
    } else {
        ini_section(text, section)
    }
}

/// `[tool.pytest]` (pytest 9) or `[tool.pytest.ini_options]` of a `pyproject.toml`. pytest takes
/// the native table only when it has keys besides `ini_options`, so an empty `[tool.pytest]`
/// leaves the choice to the files after it.
fn pyproject_section(text: &str) -> Option<PytestSection> {
    let table = toml::from_str::<toml::Table>(text).ok()?;
    let pytest = table.get("tool")?.get("pytest")?.as_table()?;
    let mut native = pytest
        .iter()
        .filter(|(key, _)| *key != "ini_options")
        .peekable();
    if native.peek().is_some() {
        return Some(section_of(PytestFormat::Toml, native));
    }
    let options = pytest.get("ini_options")?.as_table()?;
    Some(section_of(PytestFormat::IniOptions, options.iter()))
}

/// The `[pytest]` table of a `pytest.toml`.
fn toml_section(text: &str, section: &str) -> Option<PytestSection> {
    let table = toml::from_str::<toml::Table>(text).ok()?;
    let settings = table.get(section)?.as_table()?;
    Some(section_of(PytestFormat::Toml, settings.iter()))
}

fn section_of<'a>(
    format: PytestFormat,
    entries: impl Iterator<Item = (&'a String, &'a toml::Value)>,
) -> PytestSection {
    let entries = entries.map(|(key, value)| (key.clone(), PytestValue::of_toml(value)));
    PytestSection {
        format,
        entries: entries.collect(),
    }
}

/// The section `section` of an ini file.
fn ini_section(text: &str, section: &str) -> Option<PytestSection> {
    let options = ini::iniconfig_section(text, section)?;
    let text = |(key, lines): (String, Vec<String>)| (key, PytestValue::Text(lines.join("\n")));
    Some(PytestSection {
        format: PytestFormat::Ini,
        entries: options.into_iter().map(text).collect(),
    })
}

/// The words of `text` as pytest splits a string setting of an argument type ([`split_posix`]).
/// One it cannot split, with which pytest does not start, is split at whitespace.
pub fn shell_words(text: &str) -> Vec<String> {
    split_posix(text).unwrap_or_else(|| text.split_whitespace().map(str::to_owned).collect())
}

/// `shlex.split` of Python: a space, a tab and a line break separate words, a backslash quotes the
/// next character (inside double quotes only `"` and `\`), and quotes group. `None` when a quote or
/// a backslash is left open, which is an error in Python.
pub fn split_posix(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = None::<String>;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => words.extend(word.take()),
            '\'' => {
                let current = word.get_or_insert_default();
                while let Some(c) = Some(chars.next()?).filter(|c| *c != '\'') {
                    current.push(c);
                }
            }
            '"' => {
                let current = word.get_or_insert_default();
                while let Some(c) = Some(chars.next()?).filter(|c| *c != '"') {
                    if c != '\\' {
                        current.push(c);
                        continue;
                    }
                    let escaped = chars.next()?;
                    if !matches!(escaped, '"' | '\\') {
                        current.push(c);
                    }
                    current.push(escaped);
                }
            }
            '\\' => word.get_or_insert_default().push(chars.next()?),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Some(words)
}

/// Whether pytest options load or disable a plugin: `-p name`, `-pname`, or `-p no:name` (a
/// disabled plugin of pytest's own takes its fixtures away).
fn loads_plugin(options: &str) -> bool {
    options
        .split_whitespace()
        .any(|o| o == "-p" || (o.starts_with("-p") && !o.starts_with("--")))
}

/// The files the project's pytest settings name as test files: the `python_files` patterns of
/// the settings file pytest uses, below its `testpaths` when one of them finds something. pytest's
/// own default names are not in it (`heki_effect::code_kind` adds them). Two are equal when their
/// settings say the same, whatever the folders of each hold.
#[derive(Debug, Clone, Default)]
pub struct TestFiles {
    python_files: Vec<String>,
    testpaths: Vec<String>,
    /// Whether `testpaths` name packages (`--pyargs`), which pytest imports and never looks up as
    /// paths.
    of_packages: bool,
    /// The words of `addopts` that are no options: values of options, or the paths pytest starts
    /// at instead of `testpaths`.
    words: Vec<String>,
    /// Whether none of `testpaths` finds something: pytest searches the whole project then.
    finds_nothing: bool,
    /// The patterns without a `/`, matched against the file name.
    names: GlobSet,
    /// The patterns with a `/`, matched against the end of the path.
    paths: GlobSet,
    below: Vec<testpaths::Entry>,
}

impl PartialEq for TestFiles {
    fn eq(&self, other: &Self) -> bool {
        (self.settings(), self.of_packages) == (other.settings(), other.of_packages)
    }
}

impl Eq for TestFiles {}

impl TestFiles {
    /// The test files of the settings file pytest uses at `root`, with the folders on the disk.
    pub fn read(root: &Path) -> Self {
        Self::of(&resolve_pytest_settings(root, None))
    }

    /// The test files pytest finds with `settings` when it is started without arguments in their
    /// `rootdir`, whose folders on the disk say whether `testpaths` count: they do unless all of
    /// them are known to find nothing. A lookup that gives up in a large tree does not know, nor
    /// does one beside an `addopts` with the name of a path, which may be where pytest starts.
    pub fn of(settings: &PytestSettings) -> Self {
        Self::unplaced(settings).placed_in(&settings.rootdir, &Disk)
    }

    /// [`Self::read`] with the folders of `files`.
    pub fn read_in(root: &Path, files: &dyn ProjectFiles) -> Self {
        Self::unplaced(&resolve_pytest_settings(root, None)).placed_in(root, files)
    }

    fn unplaced(settings: &PytestSettings) -> Self {
        let python_files = settings.python_files().unwrap_or_default();
        let files = Self::new(python_files, settings.testpaths());
        if files.testpaths.is_empty() {
            return files;
        }
        let addopts = settings.addopts();
        Self {
            of_packages: addopts.iter().any(|option| option == "--pyargs"),
            words: (addopts.into_iter())
                .filter(|word| !word.starts_with('-'))
                .collect(),
            ..files
        }
    }

    /// The test files the same settings name in `files`, another state of the project at `root`.
    pub fn placed_in(self, root: &Path, files: &dyn ProjectFiles) -> Self {
        Self {
            finds_nothing: self.finds_nothing_in(root, files),
            ..self
        }
    }

    /// Whether [`Self::placed_in`] `files` names other test files than this does: a folder
    /// `testpaths` name came, or the last one went.
    pub fn moved(&self, root: &Path, files: &dyn ProjectFiles) -> bool {
        self.finds_nothing_in(root, files) != self.finds_nothing
    }

    /// Without `python_files` these are none wherever pytest starts, and no folder is looked at.
    fn finds_nothing_in(&self, root: &Path, files: &dyn ProjectFiles) -> bool {
        let is_path = |word: &String| {
            let path = word.split("::").next().unwrap_or_default();
            files.exists(&root.join(path))
        };
        !self.python_files.is_empty()
            && !self.of_packages
            && (self.below.iter()).all(|entry| entry.finds_nothing(root, files))
            && !self.words.iter().any(is_path)
    }

    /// Whether `rel_path` (POSIX, relative to the project root) is something that `testpaths`
    /// find, so that these may be other files without it.
    pub fn starts_at(&self, rel_path: &str) -> bool {
        !self.python_files.is_empty() && self.below.iter().any(|entry| entry.holds(rel_path))
    }

    /// The `python_files` patterns and the `testpaths` the settings give, whether these find
    /// anything or not ([`Self::in_effect`]).
    pub fn settings(&self) -> (&[String], &[String]) {
        (&self.python_files, &self.testpaths)
    }

    /// The `python_files` patterns, and the `testpaths` when pytest starts at them: everything
    /// [`Self::contains`] depends on, in a form that compares and prints stably.
    pub fn in_effect(&self) -> (&[String], &[String]) {
        let testpaths: &[String] = if self.finds_nothing {
            &[]
        } else {
            &self.testpaths
        };
        (&self.python_files, testpaths)
    }

    /// The test files where pytest starts at `testpaths`.
    fn new(python_files: Vec<String>, testpaths: Vec<String>) -> Self {
        let set = |patterns: &mut dyn Iterator<Item = String>| {
            let mut builder = GlobSetBuilder::new();
            patterns.filter_map(|p| Glob::new(&p).ok()).for_each(|g| {
                builder.add(g);
            });
            builder.build().unwrap_or_default()
        };
        let (with_separator, plain): (Vec<&String>, Vec<&String>) =
            python_files.iter().partition(|p| p.contains('/'));
        let names = set(&mut plain.into_iter().cloned());
        // pytest matches a pattern with a separator against the absolute path, after a leading
        // `*/`, and `*` crosses separators there (`fnmatch`).
        let paths = set(&mut with_separator.iter().map(|p| format!("*/{p}")));
        let mut testpaths: Vec<String> = (testpaths.iter())
            .map(|t| t.trim_start_matches("./").to_owned())
            .collect();
        // A test path at the root (`.`) leaves every file below it.
        if (testpaths.iter()).any(|t| matches!(t.trim_end_matches('/'), "" | ".")) {
            testpaths.clear();
        }
        let below = testpaths.iter().map(|t| testpaths::Entry::of(t)).collect();
        Self {
            python_files,
            testpaths,
            of_packages: false,
            words: Vec::new(),
            finds_nothing: false,
            names,
            paths,
            below,
        }
    }

    /// Whether the project file `rel_path` (POSIX, relative to the project root) is one of them.
    pub fn contains(&self, rel_path: &str) -> bool {
        if self.python_files.is_empty() {
            return false;
        }
        let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
        let named = self.names.is_match(name) || self.paths.is_match(format!("/{rel_path}"));
        let everywhere = self.in_effect().1.is_empty();
        named && (everywhere || self.below.iter().any(|entry| entry.holds(rel_path)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compiles only while `TestFiles` is `Send` and `Sync`.
    #[test]
    fn threads_share_the_test_files() {
        let files = TestFiles::default();
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(!files.contains("a.py")));
            scope.spawn(|| assert!(!files.contains("b.py")));
        });
        let moved = std::thread::spawn(move || files == TestFiles::default());
        assert!(moved.join().unwrap());
    }

    fn pyproject_open(text: &str) -> bool {
        pyproject_section(text).is_some_and(|section| discovery_open(&section))
    }

    fn ini_open(text: &str, section: &str) -> bool {
        ini_section(text, section).is_some_and(|section| discovery_open(&section))
    }

    fn test_files(python_files: &str, testpaths: &str) -> TestFiles {
        let words = |s: &str| s.split_whitespace().map(str::to_owned).collect();
        TestFiles::new(words(python_files), words(testpaths))
    }

    #[test]
    fn configured_test_files() {
        let cases: &[(&str, &str, &str, bool)] = &[
            ("tests.py test_*.py", "", "app/tests.py", true),
            ("tests.py test_*.py", "", "app/contests.py", false),
            ("check_*.py", "", "check_io.py", true),
            ("*.py", "tests", "tests/unit/models.py", true),
            ("*.py", "tests", "app/models.py", false),
            ("*.py", "src/*/tests", "src/app/tests/models.py", true),
            ("*.py", "./tests/ .", "app/models.py", true),
            ("*.py", "tests/test_io.py", "tests/test_io.py", true),
            ("suite/*_spec.py", "", "pkg/suite/io_spec.py", true),
            ("suite/*_spec.py", "", "pkg/io_spec.py", false),
            ("", "tests", "tests/test_io.py", false),
        ];
        for (python_files, testpaths, path, expected) in cases {
            assert_eq!(
                test_files(python_files, testpaths).contains(path),
                *expected,
                "{python_files} {testpaths} {path}"
            );
        }
        assert_eq!(test_files("a.py", "t"), test_files("a.py", "t"));
        assert_ne!(test_files("a.py", "t"), test_files("a.py", ""));
    }

    #[test]
    fn settings_sections() {
        let words = |section: Option<PytestSection>| -> Vec<(String, Vec<String>)> {
            (section.unwrap().entries.into_iter())
                .map(|(k, v)| (k, v.args()))
                .collect()
        };
        assert_eq!(
            words(ini_section(
                "[pytest]\npython_files =\n    tests.py\n    test_*.py\n; note\ntestpaths: tests\n",
                "pytest"
            )),
            [
                (
                    "python_files".into(),
                    vec!["tests.py".into(), "test_*.py".into()]
                ),
                ("testpaths".into(), vec!["tests".into()]),
            ]
        );
        assert_eq!(ini_section("[other]\npython_files = x\n", "pytest"), None);
        assert!(ini_section("[pytest] # discovery\npython_files = x\n", "pytest").is_some());
        assert!(ini_section("[pytest];c\n", "pytest").is_some());
        assert_eq!(
            words(section_in(
                "pytest.toml",
                "pytest",
                "[pytest]\npython_files = [\"a.py\"]\n"
            )),
            [("python_files".into(), vec!["a.py".into()])]
        );
        assert_eq!(
            words(pyproject_section(
                "[tool.pytest]\npython_files = [\"tests.py\", 1]\ntestpaths = \"tests\"\n"
            )),
            [
                ("python_files".into(), vec!["tests.py".into()]),
                ("testpaths".into(), vec!["tests".into()]),
            ]
        );
        assert_eq!(pyproject_section("[tool]\npytest = 1\n"), None);
        assert_eq!(pyproject_section("[tool.pytest]\n"), None);
        assert!(pyproject_section("[tool.pytest.ini_options]\n").is_some());
        assert!(pyproject_section("[tool.pytest]\nx = 1\n[tool.pytest.ini_options]\n").is_some());
        assert_eq!(
            words(ini_section(
                "[pytest]\ntestpaths =\n    [ab]\n[ pytest ]\n[tool:pytest]\n",
                "pytest"
            )),
            [("testpaths".into(), vec!["[ab]".into()])]
        );
        assert_eq!(ini_section(" [pytest]\n", "pytest"), None);
        assert_eq!(
            words(ini_section("[pytest]\ntestpaths = a\n[open\n", "pytest")),
            [("testpaths".into(), vec!["a".into(), "[open".into()])]
        );
        assert_eq!(ini_section("[ pytest ]\n", "pytest"), None);
        assert_eq!(
            words(pyproject_section(
                "[tool.pytest]\npython_files = [\"check *.py\"]\n"
            )),
            [("python_files".into(), vec!["check *.py".into()])]
        );
    }

    #[test]
    fn shell_words_split_like_shlex() {
        let cases: &[(&str, &[&str])] = &[
            ("a b\n c", &["a", "b", "c"]),
            ("\"check *.py\" 'x y' z", &["check *.py", "x y", "z"]),
            ("a\\ b \"q\\\"r\" \"s\\t\"", &["a b", "q\"r", "s\\t"]),
            ("''", &[""]),
            ("a'b c'd", &["ab cd"]),
            ("\"open x", &["\"open", "x"]),
            ("a\\", &["a\\"]),
            ("'open", &["'open"]),
            ("\"open\\", &["\"open\\"]),
            ("no\u{a0}break\x0cfeed", &["no\u{a0}break\x0cfeed"]),
        ];
        for (text, expected) in cases {
            assert_eq!(shell_words(text), *expected, "{text}");
        }
        assert_eq!(pyproject_section("not toml ["), None);
    }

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

    /// A folder of its own with `files`, removed at the end.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = format!("heki_pytest_{name}_{}", std::process::id());
            let project = Self(std::env::temp_dir().join(folder));
            for (file, text) in files {
                let path = project.0.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            project
        }

        fn resolve(&self, config: Option<&str>) -> PytestSettings {
            resolve_pytest_settings(&self.0, config.map(Path::new))
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const FILTER: &str = "ignore:Message with 'quotes' and spaces:DeprecationWarning";

    #[test]
    fn lines_are_split_only_where_pytest_takes_arguments() {
        let ini = format!(
            "addopts = -ra \"--ignore=a b\"\nfilterwarnings =\n    error\n\n    # note\n    {FILTER}\n\
             markers = slow: takes \"long\" time\n    db(name): it's a database\n\
             env =\n    HOME = /a b\nnorecursedirs = .git build\n"
        );
        let options = format!(
            "addopts = \"-ra '--ignore=a b'\"\nfilterwarnings = [\"error\", \"{FILTER}\"]\n\
             markers = '''\nslow: takes \"long\" time\n  db(name): it's a database\n'''\n\
             env = \"HOME = /a b\"\nnorecursedirs = \".git build\"\n"
        );
        let native = format!(
            "addopts = [\"-ra\", \"--ignore=a b\"]\nfilterwarnings = [\"error\", \"{FILTER}\"]\n\
             markers = ['slow: takes \"long\" time', \"db(name): it's a database\"]\n\
             env = [\"HOME = /a b\"]\nnorecursedirs = [\".git\", \"build\"]\n"
        );
        for (i, (file, table, text, format)) in [
            ("pytest.ini", "pytest", &ini, PytestFormat::Ini),
            ("setup.cfg", "tool:pytest", &ini, PytestFormat::Ini),
            (
                "pyproject.toml",
                "tool.pytest.ini_options",
                &options,
                PytestFormat::IniOptions,
            ),
            ("pyproject.toml", "tool.pytest", &native, PytestFormat::Toml),
            ("pytest.toml", "pytest", &native, PytestFormat::Toml),
        ]
        .into_iter()
        .enumerate()
        {
            let text = format!("[{table}]\n{text}");
            let project = Project::new(&format!("lines_{i}"), &[(file, &text)]);
            let settings = project.resolve(None);
            assert_eq!(settings.format, Some(format), "{file}");
            assert_eq!(settings.config_path, Some(project.0.join(file)));
            assert_eq!(settings.rootdir, project.0);
            assert_eq!(settings.addopts(), ["-ra", "--ignore=a b"], "{file}");
            assert_eq!(settings.filterwarnings(), ["error", FILTER], "{file}");
            assert_eq!(
                settings.markers(),
                ["slow: takes \"long\" time", "db(name): it's a database"],
                "{file}"
            );
            let env = settings.value("env").unwrap();
            assert_eq!(env.linelist(), ["HOME = /a b"], "{file}");
            assert_eq!(settings.norecursedirs().unwrap(), [".git", "build"]);
            assert_eq!(settings.python_files(), None);
            assert_eq!(settings.testpaths(), [""; 0]);
        }
    }

    #[test]
    fn toml_values_that_are_no_text() {
        let text = "[tool.pytest.ini_options]\ntimeout = 60\nlog_cli = true\nxfail_strict = false\n\
                    ratio = 1.5\ntable = { a = 1 }\nmixed = [\"a\", 1]\n";
        let section = section_in("pyproject.toml", "tool.pytest", text).unwrap();
        let value = |key: &str| {
            let (_, value) = section.entries.iter().find(|(k, _)| k == key).unwrap();
            (value.args().join(" "), value.linelist().join(" "))
        };
        for (key, expected) in [
            ("timeout", "60"),
            ("log_cli", "True"),
            ("xfail_strict", "False"),
            ("ratio", "1.5"),
            ("table", ""),
            ("mixed", "a"),
        ] {
            assert_eq!(value(key), (expected.into(), expected.into()), "{key}");
        }
    }

    #[test]
    fn the_file_named_on_the_command_line_is_read_by_its_name_or_suffix() {
        const INI: &str = "[pytest]\nmarkers = here\n[tool:pytest]\nmarkers = cfg\n";
        const TOOL: &str = "[tool.pytest]\nmarkers = [\"here\"]\n";
        const TABLE: &str = "[pytest]\nmarkers = [\"here\"]\n";
        const BOTH: &str = "[tool.pytest]\nmarkers = [\"here\"]\n[pytest]\nmarkers = [\"no\"]\n";
        let (ini, toml) = (Some(PytestFormat::Ini), Some(PytestFormat::Toml));
        for (i, (file, text, format, marker)) in [
            ("conf/my.ini", INI, ini, "here"),
            ("conf/my.cfg", INI, ini, "cfg"),
            ("conf/setup.cfg", INI, ini, "cfg"),
            ("conf/my.toml", TOOL, toml, "here"),
            ("conf/my.toml", TABLE, toml, "here"),
            ("conf/my.toml", BOTH, toml, "here"),
            ("conf/pytest.toml", TABLE, toml, "here"),
            ("conf/pytest.toml", TOOL, toml, ""),
            ("conf/pyproject.toml", TOOL, toml, "here"),
            ("conf/pyproject.toml", TABLE, None, ""),
            ("conf/pytest.ini", "", ini, ""),
            ("conf/tox.ini", "[tox]\n", None, ""),
            ("conf/my.txt", INI, None, ""),
            ("conf/none", INI, None, ""),
        ]
        .into_iter()
        .enumerate()
        {
            let root_settings = ("pytest.ini", "[pytest]\nmarkers = root\n");
            let project = Project::new(&format!("named_{i}"), &[(file, text), root_settings]);
            let settings = project.resolve(Some(file));
            assert_eq!(settings.markers().join(" "), marker, "{file} {text}");
            assert_eq!(settings.format, format, "{file} {text}");
            assert_eq!(settings.config_path, Some(project.0.join(file)));
            assert_eq!(settings.rootdir, project.0.join("conf"), "{file}");
        }
        let project = Project::new("named_missing", &[("pytest.ini", INI)]);
        let settings = project.resolve(Some("other.ini"));
        assert_eq!(settings.config_path, Some(project.0.join("other.ini")));
        assert_eq!((settings.format, &settings.rootdir), (None, &project.0));
    }

    #[test]
    fn a_pyproject_without_settings_is_named_when_no_file_has_any() {
        let project = ("pyproject.toml", "[project]\nname = \"a\"\n");
        let tox = ("tox.ini", "[pytest]\nmarkers = a\n");
        let alone = Project::new("bare", &[project, ("setup.cfg", "[metadata]\n")]);
        let settings = alone.resolve(None);
        assert_eq!(settings.config_path, Some(alone.0.join("pyproject.toml")));
        assert_eq!(settings.format, None);
        let beside = Project::new("bare_tox", &[project, tox]);
        let settings = beside.resolve(None);
        assert_eq!(settings.config_path, Some(beside.0.join("tox.ini")));
        let nothing = Project::new("nothing", &[("a.py", "")]);
        assert_eq!(nothing.resolve(None).config_path, None);
    }

    #[test]
    fn overrides_win_over_the_file_and_are_read_as_ini_values() {
        let text = "[pytest]\npython_files = [\"a b.py\"]\nmarkers = [\"slow\"]\n";
        let project = Project::new("overrides", &[("pytest.toml", text)]);
        let settings = project.resolve(None);
        let filters = format!("filterwarnings=error\n{FILTER}");
        let overridden = (settings.clone())
            .with_overrides(["python_files=x.py", "python_files=c.py 'd e.py'", &filters])
            .unwrap();
        assert_eq!(overridden.python_files().unwrap(), ["c.py", "d e.py"]);
        assert_eq!(overridden.filterwarnings(), ["error", FILTER]);
        assert_eq!(overridden.markers(), ["slow"]);
        let emptied = settings.clone().with_overrides(["python_files="]).unwrap();
        assert_eq!(emptied.python_files().unwrap(), [""; 0]);
        assert_eq!(settings.python_files().unwrap(), ["a b.py"]);
        assert_eq!(settings.python_classes(), None);
        assert_eq!(settings.python_functions(), None);
        let refused = settings.with_overrides(["python_files"]).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "`-o` takes `option=value`, not `python_files`"
        );
    }

    #[test]
    fn testpaths_that_find_nothing_leave_the_whole_project() {
        let ini = "[pytest]\npython_files = check_*.py\ntestpaths = suite nonexistent_*\n";
        let project = Project::new("fallback", &[("pytest.ini", ini), ("app/check_io.py", "")]);
        let everywhere = TestFiles::read(&project.0);
        assert!(everywhere.contains("app/check_io.py"));
        assert_eq!(everywhere.settings().1, ["suite", "nonexistent_*"]);
        assert_eq!(everywhere.in_effect().1, [""; 0]);
        assert!(!everywhere.moved(&project.0, &Disk));

        std::fs::create_dir(project.0.join("suite")).unwrap();
        assert!(everywhere.moved(&project.0, &Disk));
        let below = everywhere.clone().placed_in(&project.0, &Disk);
        assert!(!below.contains("app/check_io.py"));
        assert!(below.contains("suite/check_io.py"));
        assert_eq!(below.in_effect(), below.settings());
        assert_eq!(below, everywhere, "the settings are the same");
        assert!(!below.moved(&project.0, &Disk));

        std::fs::remove_dir(project.0.join("suite")).unwrap();
        assert!(below.moved(&project.0, &Disk));
        // The folders say nothing about a project that names no test files.
        let unnamed = "[pytest]\ntestpaths = nowhere\n";
        std::fs::write(project.0.join("pytest.ini"), unnamed).unwrap();
        for unnamed in [TestFiles::read(&project.0), TestFiles::default()] {
            assert!(!unnamed.moved(&project.0, &Disk));
            assert_eq!(unnamed.in_effect(), unnamed.settings());
        }
    }

    #[test]
    fn packages_testpaths_name_are_not_looked_up() {
        let ini = "[pytest]\npython_files = check_*.py\ntestpaths = suite.ext\n";
        let project = Project::new("packages", &[("pytest.ini", ini)]);
        let paths = TestFiles::read(&project.0);
        assert!(paths.contains("app/check_io.py"));
        let options = format!("{ini}addopts = -q --pyargs\n");
        std::fs::write(project.0.join("pytest.ini"), options).unwrap();
        let packages = TestFiles::read(&project.0);
        assert!(!packages.contains("app/check_io.py"));
        assert!(!packages.moved(&project.0, &Disk));
        assert_ne!(packages, paths, "the same words name something else");
        // Without `testpaths` the option changes nothing.
        let everywhere = |options: &str| {
            let ini = format!("[pytest]\npython_files = check_*.py\n{options}");
            std::fs::write(project.0.join("pytest.ini"), ini).unwrap();
            TestFiles::read(&project.0)
        };
        assert_eq!(everywhere("addopts = --pyargs\n"), everywhere(""));
    }

    #[test]
    fn a_path_in_addopts_may_be_where_pytest_starts() {
        let settings = |addopts: &str| {
            format!(
                "[pytest]\npython_files = check_*.py\ntestpaths = nowhere\naddopts = {addopts}\n"
            )
        };
        let project = Project::new("addopts", &[("suite/check_db.py", "")]);
        for (addopts, everywhere) in [
            ("-n auto -m 'not slow'", true),
            ("-q suite", false),
            ("suite/check_db.py::test_one", false),
        ] {
            std::fs::write(project.0.join("pytest.ini"), settings(addopts)).unwrap();
            let files = TestFiles::read(&project.0);
            assert_eq!(files.contains("app/check_io.py"), everywhere, "{addopts}");
        }
    }

    #[test]
    fn resolves_pythonpath_bool_settings_and_upward_ancestors() {
        let project = Project::new("upward", &[("sub/pkg/test_a.py", "")]);
        std::fs::write(
            project.0.join("pyproject.toml"),
            "[tool.pytest.ini_options]\npythonpath = [\"src\", \"python\"]\nrequired_plugins = [\"pytest-asyncio>=0.23\"]\nusefixtures = [\"db\"]\nxfail_strict = true\nconsider_namespace_packages = false\n",
        )
        .unwrap();
        let sub = project.0.join("sub/pkg");
        let found = resolve_pytest_settings_upward(&sub, Some(&project.0), None);
        assert_eq!(found.rootdir, project.0);
        assert_eq!(found.pythonpath(), vec!["src", "python"]);
        assert_eq!(found.required_plugins(), vec!["pytest-asyncio>=0.23"]);
        assert_eq!(found.usefixtures(), vec!["db"]);
        assert_eq!(found.xfail_strict(), Some(true));
        assert_eq!(found.consider_namespace_packages(), Some(false));
        assert_eq!(found.effective_norecursedirs().len(), 9);

        let custom = project.0.join("custom.ini");
        std::fs::write(
            &custom,
            "[pytest]\nxfail_strict = maybe\nconsider_namespace_packages = true false\n",
        )
        .unwrap();
        let explicit = resolve_pytest_settings_upward(&sub, Some(&project.0), Some(&custom));
        assert_eq!(explicit.xfail_strict(), None);
        assert_eq!(explicit.consider_namespace_packages(), None);

        let plain = Project::new(
            "upward_fallback",
            &[
                ("pyproject.toml", "[project]\nname = \"demo\"\n"),
                ("nested/test_x.py", ""),
            ],
        );
        let fallback =
            resolve_pytest_settings_upward(&plain.0.join("nested"), Some(&plain.0), None);
        assert_eq!(fallback.rootdir, plain.0);

        let bare = Project::new("upward_bare", &[("sub/test_b.py", "")]);
        let bare_sub = bare.0.join("sub");
        let bare_found = resolve_pytest_settings_upward(&bare_sub, Some(&bare.0), None);
        assert_eq!(bare_found.rootdir, bare_sub);
    }
}
