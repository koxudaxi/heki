//! uv's workspaces: the root above a directory and the packages its `[tool.uv.workspace]` table
//! takes in. The rules are those of uv 0.13 (`uv workspace list --paths`), read from its source:
//! the nearest `pyproject.toml` above a project decides alone, `exclude` wins over `members`, and
//! the patterns are those of the `glob` crate. uv is never run.

use crate::{normalize_distribution, settings_files};
use ::glob::{MatchOptions, Pattern, PatternError};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use toml::Value;

const MANIFEST: &str = "pyproject.toml";

/// A uv workspace ([`discover`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// The directory whose `pyproject.toml` holds the `[tool.uv.workspace]` table.
    pub root: PathBuf,
    /// The packages, by their directory. The root is one when it has a `[project]` table.
    pub members: Vec<Member>,
    /// Each reason found for which uv refuses to work with the workspace. The members are those
    /// that could be read in spite of them. An empty list does not prove that uv accepts the
    /// workspace: it also validates versions, requirements and its other settings.
    pub faults: Vec<Fault>,
}

/// A package of a uv workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The directory of its `pyproject.toml`, without `.` and `..`. Links are not resolved.
    pub root: PathBuf,
    /// Its `[project] name`, normalized ([`normalize_distribution`]).
    pub name: String,
}

/// Why uv refuses a workspace.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    #[error("cannot read {}: {why}", file.display())]
    Unreadable { file: PathBuf, why: String },
    #[error("the workspace pattern `{pattern}` is invalid: {why}")]
    Pattern { pattern: String, why: String },
    #[error("the workspace member {} has no `pyproject.toml`", dir.display())]
    NoManifest { dir: PathBuf },
    #[error("{} has no `[project]` table with a `name`", file.display())]
    NoProject { file: PathBuf },
    #[error("two workspace members are named `{name}`: {} and {}", first.display(), second.display())]
    SameName {
        name: String,
        first: PathBuf,
        second: PathBuf,
    },
    #[error("the workspace member {} has a `[tool.uv.workspace]` table of its own", dir.display())]
    Nested { dir: PathBuf },
}

/// The workspace uv works in from the directory `start`: the one the nearest `pyproject.toml` at
/// or above it declares, else the one that the next `pyproject.toml` above declares and takes
/// that project into. `None` when uv works without one, which holds for a project that
///
/// - is below another project or a workspace that does not take it in, whatever lies further up;
/// - sets `[tool.uv] managed = false`;
/// - has no `[project]` table and no workspace table (uv stops with an error there).
///
/// `None` does not prove that uv accepts the project itself, whose `[project]` table is not
/// checked then. The error is the fault of a file that decides this. The cache directory of uv,
/// which uv leaves out of the members, is not known here.
pub fn discover(start: &Path) -> Result<Option<Workspace>, Fault> {
    let start = std::path::absolute(start).unwrap_or_else(|_| start.to_path_buf());
    let start = without_parents(&start);
    let mut projects =
        (start.ancestors()).filter(|dir| settings_files::is_file(&dir.join(MANIFEST)));
    let Some(project) = projects.next() else {
        return Ok(None);
    };
    let manifest = Manifest::read(project)?;
    if manifest.unmanaged() {
        return Ok(None);
    }
    if manifest.workspace().is_some() {
        return Workspace::at(project, &manifest).map(Some);
    }
    let Some(root) = projects.next().filter(|_| manifest.has_project()) else {
        return Ok(None);
    };
    let manifest = Manifest::read(root)?;
    let takes_in = |globs: &[Glob]| globs.iter().any(|glob| glob.takes_in(project));
    match manifest.workspace() {
        Some(table) if takes_in(&globs(root, table, "members")?) => {
            let excluded = globs(root, table, "exclude")?;
            if excluded.iter().any(|glob| glob.excludes(project)) {
                return Ok(None);
            }
            Workspace::at(root, &manifest).map(Some)
        }
        _ => Ok(None),
    }
}

impl Workspace {
    /// The workspace the `manifest` of the directory `root` declares.
    fn at(root: &Path, manifest: &Manifest) -> Result<Self, Fault> {
        let list =
            |key: &str| (manifest.workspace()).map_or(Ok(Vec::new()), |t| globs(root, t, key));
        let (members, exclude) = (list("members")?, list("exclude")?);
        let mut workspace = Self {
            root: root.to_path_buf(),
            members: Vec::new(),
            faults: Vec::new(),
        };
        if manifest.has_project() {
            workspace.add(root, manifest);
        }
        for dir in directories(&members, &exclude) {
            if dir == root && manifest.has_project() {
                continue;
            }
            match Manifest::read(&dir) {
                Ok(manifest) if manifest.unmanaged() => {}
                Ok(manifest) => {
                    if dir != root && manifest.workspace().is_some() {
                        workspace.faults.push(Fault::Nested { dir: dir.clone() });
                    }
                    workspace.add(&dir, &manifest);
                }
                Err(_) if !settings_files::exists(&dir.join(MANIFEST)) => {
                    if !is_left_over(&dir) {
                        workspace.faults.push(Fault::NoManifest { dir });
                    }
                }
                Err(fault) => workspace.faults.push(fault),
            }
        }
        workspace.members.sort_by(|a, b| a.root.cmp(&b.root));
        let mut first: BTreeMap<&str, &Path> = BTreeMap::new();
        for Member { root, name } in &workspace.members {
            if let Some(first) = first.get(name.as_str()) {
                workspace.faults.push(Fault::SameName {
                    name: name.clone(),
                    first: first.to_path_buf(),
                    second: root.clone(),
                });
            } else {
                first.insert(name, root);
            }
        }
        Ok(workspace)
    }

    fn add(&mut self, dir: &Path, manifest: &Manifest) {
        match manifest.name() {
            Some(name) => self.members.push(Member {
                root: dir.to_path_buf(),
                name,
            }),
            None => self.faults.push(Fault::NoProject {
                file: dir.join(MANIFEST),
            }),
        }
    }
}

/// Whether uv passes over the directory `dir` a pattern names, which has no `pyproject.toml`: a
/// hidden one, or one whose files are all ignored by git, as a removed package leaves its
/// `__pycache__` behind.
fn is_left_over(dir: &Path) -> bool {
    let hidden = (dir.file_name()).is_some_and(|name| name.as_encoded_bytes().starts_with(b"."));
    let walk = || {
        (ignore::WalkBuilder::new(dir).hidden(false).build())
            .all(|entry| entry.is_ok_and(|entry| entry.path().is_dir()))
    };
    hidden || walk()
}

/// The `pyproject.toml` of a directory.
struct Manifest(toml::Table);

impl Manifest {
    fn read(dir: &Path) -> Result<Self, Fault> {
        let file = dir.join(MANIFEST);
        let table = match settings_files::read(&file) {
            Ok(text) => toml::from_str(&text).map_err(|e| e.message().to_owned()),
            Err(e) => Err(e.to_string()),
        };
        table
            .map(Self)
            .map_err(|why| Fault::Unreadable { file, why })
    }

    fn uv(&self) -> Option<&Value> {
        self.0.get("tool")?.get("uv")
    }

    fn unmanaged(&self) -> bool {
        self.uv().and_then(|uv| uv.get("managed")?.as_bool()) == Some(false)
    }

    fn workspace(&self) -> Option<&Value> {
        self.uv()?.get("workspace")
    }

    fn has_project(&self) -> bool {
        self.0.contains_key("project")
    }

    fn name(&self) -> Option<String> {
        let name = self.0.get("project")?.get("name")?.as_str()?;
        Some(normalize_distribution(name)).filter(|name| !name.is_empty())
    }
}

/// The patterns `key` lists in the workspace `table` of the directory `root`.
fn globs(root: &Path, table: &Value, key: &str) -> Result<Vec<Glob>, Fault> {
    let patterns = (table
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten())
    .filter_map(Value::as_str);
    let glob = |pattern: &str| {
        Glob::new(root, pattern).map_err(|e| Fault::Pattern {
            pattern: pattern.to_owned(),
            why: e.msg.to_owned(),
        })
    };
    patterns.map(glob).collect()
}

/// The absolute `path` after every `..` in it, by its names alone, as uv takes it.
fn without_parents(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => _ = out.pop(),
            other => out.push(other),
        }
    }
    out
}

/// The directory a workspace `pattern` starts at and the names below it, after every `.` and
/// `..` in it: `root`, unless the pattern leaves it.
fn anchored<'p>(root: &Path, pattern: &'p str) -> (PathBuf, Vec<&'p str>) {
    let mut base = root.to_path_buf();
    let mut below = Vec::new();
    for component in Path::new(pattern).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if below.pop().is_none() {
                    base.pop();
                }
            }
            Component::Normal(name) => below.extend(name.to_str()),
            Component::Prefix(_) | Component::RootDir => base.push(component),
        }
    }
    (base, below)
}

/// A pattern of `members` or `exclude`, in the syntax of the `glob` crate: `*`, `?`, `[a-z]`,
/// `[!a-z]`, and `**` as a whole name for any number of directories. Braces and backslashes have
/// no meaning of their own.
struct Glob {
    base: PathBuf,
    below: Pattern,
    /// The names of `below`, each as a pattern.
    names: Vec<Pattern>,
}

impl Glob {
    fn new(root: &Path, pattern: &str) -> Result<Self, PatternError> {
        let (base, names) = anchored(root, pattern);
        Ok(Self {
            base,
            below: Pattern::new(&names.join("/"))?,
            names: (names.into_iter().map(Pattern::new)).collect::<Result<_, _>>()?,
        })
    }

    /// Whether the pattern of a member names `dir`: a `*` stays within a name.
    fn takes_in(&self, dir: &Path) -> bool {
        let options = MatchOptions {
            require_literal_separator: true,
            ..MatchOptions::new()
        };
        (dir.strip_prefix(&self.base)).is_ok_and(|dir| self.below.matches_path_with(dir, options))
    }

    /// Whether the pattern of an exclusion names `dir`: a `*` crosses separators, so `old*` leaves
    /// out everything below `old` too.
    fn excludes(&self, dir: &Path) -> bool {
        (dir.strip_prefix(&self.base)).is_ok_and(|dir| self.below.matches_path(dir))
    }
}

/// The directories the `members` patterns name and no `exclude` pattern does, whether they hold a
/// package or not. Only `**` looks below the directories a pattern spells out, and it does not
/// follow links, which may loop (uv follows them): a link it finds is a directory of its own.
fn directories(members: &[Glob], exclude: &[Glob]) -> BTreeSet<PathBuf> {
    let mut search = Search::default();
    for glob in members {
        search.seen.clear();
        if glob.base.is_dir() {
            search.below(&glob.base, &glob.names);
        }
    }
    let mut found = search.found;
    found.retain(|dir| !exclude.iter().any(|glob| glob.excludes(dir)));
    found
}

/// The search for the directories of one pattern.
#[derive(Default)]
struct Search {
    /// Each directory looked at, with the number of names left to match there: several `**` reach
    /// a directory on several ways.
    seen: BTreeSet<(PathBuf, usize)>,
    found: BTreeSet<PathBuf>,
}

impl Search {
    fn below(&mut self, dir: &Path, names: &[Pattern]) {
        if !self.seen.insert((dir.to_path_buf(), names.len())) {
            return;
        }
        let Some((name, rest)) = names.split_first() else {
            self.found.insert(dir.to_path_buf());
            return;
        };
        if name.as_str() == "**" {
            if !rest.is_empty() {
                self.below(dir, rest);
            }
            for child in directories_in(dir) {
                if rest.is_empty() {
                    self.found.insert(child.clone());
                }
                if !child.is_symlink() {
                    self.below(&child, names);
                }
            }
        } else if name.as_str().contains(['*', '?', '[']) {
            for child in directories_in(dir) {
                let named = child.file_name().and_then(|n| n.to_str());
                if named.is_some_and(|n| name.matches(n)) {
                    self.below(&child, rest);
                }
            }
        } else {
            let child = dir.join(name.as_str());
            if child.is_dir() {
                self.below(&child, rest);
            }
        }
    }
}

/// The directories in `dir`, and the links to one.
fn directories_in(dir: &Path) -> BTreeSet<PathBuf> {
    (dir.read_dir().into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project of `files` in a folder of its own, removed at the end.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let folder = format!("heki_uv_workspace_{name}_{}", std::process::id());
            let project = Self(std::env::temp_dir().join(folder));
            for (path, text) in files {
                let path = project.0.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            project
        }

        /// The path `dir` below the project, with `/`.
        fn shown(&self, dir: &Path) -> String {
            let below = dir.strip_prefix(&self.0).unwrap();
            below.to_str().unwrap().replace('\\', "/")
        }

        /// The root, the members and the faults of the workspace of `start`.
        fn workspace(&self, start: &str) -> Option<(String, Vec<String>, Vec<Fault>)> {
            let found = discover(&self.0.join(start)).unwrap()?;
            let members = (found.members.iter())
                .map(|member| format!("{} {}", self.shown(&member.root), member.name))
                .collect();
            Some((self.shown(&found.root), members, found.faults))
        }

        /// The directories of the members of the workspace at the top, without a fault.
        fn members(&self) -> Vec<String> {
            let found = discover(&self.0).unwrap().unwrap();
            assert_eq!(found.faults, []);
            found
                .members
                .iter()
                .map(|member| self.shown(&member.root))
                .collect()
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const TOP: &str = "[project]\nname = \"top\"\n[tool.uv.workspace]\n";
    const A: &str = "[project]\nname = \"Pkg_A\"\n";
    const B: &str = "[project]\nname = \"b\"\n";

    fn top(settings: &str) -> String {
        format!("{TOP}{settings}\n")
    }

    #[test]
    fn a_workspace_is_found_from_each_of_its_directories() {
        let project = Project::new(
            "found",
            &[
                (
                    "pyproject.toml",
                    &top("members = [\"packages/*\"]\nexclude = [\"*/old\"]"),
                ),
                ("packages/b/pyproject.toml", B),
                ("packages/a/pyproject.toml", A),
                ("packages/old/pyproject.toml", B),
                ("packages/README.md", ""),
                ("examples/one/pyproject.toml", B),
                ("examples/one/inner/pyproject.toml", A),
            ],
        );
        let members = [" top", "packages/a pkg-a", "packages/b b"].map(str::to_owned);
        let expected = Some((String::new(), members.to_vec(), Vec::new()));
        for start in [
            "",
            "packages",
            "packages/a",
            "packages/b/src/b",
            "examples",
            "examples/..",
        ] {
            assert_eq!(project.workspace(start), expected, "{start}");
        }
        // One left out, one no pattern names, and one below that: each is a project by itself.
        for start in ["packages/old", "examples/one", "examples/one/inner"] {
            assert_eq!(project.workspace(start), None, "{start}");
        }
    }

    #[test]
    fn a_root_without_a_project_is_no_member() {
        let virtual_root = "[tool.uv.workspace]\nmembers = [\"a\"]\n";
        let files = [("pyproject.toml", virtual_root), ("a/pyproject.toml", A)];
        assert_eq!(Project::new("virtual", &files).members(), ["a"]);
        let named = "[tool.uv.workspace]\nmembers = [\".\"]\n";
        let project = Project::new("named_root", &[("pyproject.toml", named)]);
        let file = project.0.join("pyproject.toml");
        let faults = vec![Fault::NoProject { file }];
        assert_eq!(
            project.workspace(""),
            Some((String::new(), Vec::new(), faults))
        );
    }

    #[test]
    fn projects_uv_does_not_manage() {
        let unmanaged = format!("{A}[tool.uv]\nmanaged = false\n");
        let project = Project::new(
            "unmanaged",
            &[
                ("pyproject.toml", &top("members = [\"*\"]")),
                ("a/pyproject.toml", &unmanaged),
                ("b/pyproject.toml", B),
                ("other/pyproject.toml", "[tool.other]\n"),
            ],
        );
        assert_eq!(project.workspace("a"), None);
        assert_eq!(project.workspace("other"), None);
        let (_, members, faults) = project.workspace("b").unwrap();
        assert_eq!(members, [" top", "b b"]);
        let file = project.0.join("other").join("pyproject.toml");
        assert_eq!(faults, [Fault::NoProject { file }]);
        let nothing = Project::new("nothing", &[("src/x.py", "")]);
        assert_eq!(nothing.workspace("src"), None);
    }

    #[test]
    fn the_nearest_file_above_a_project_decides() {
        let project = Project::new(
            "nearest",
            &[
                ("pyproject.toml", &top("members = [\"a/b\"]")),
                ("a/pyproject.toml", A),
                ("a/b/pyproject.toml", B),
            ],
        );
        assert_eq!(project.members(), ["", "a/b"]);
        assert_eq!(project.workspace("a/b"), None);
        let alone = Project::new("alone", &[("pyproject.toml", A)]);
        assert_eq!(alone.workspace(""), None);
    }

    #[test]
    fn patterns_name_directories_as_uv_reads_them() {
        let files = [
            ("libs/pyproject.toml", "[project]\nname = \"libs\"\n"),
            ("libs/x/pyproject.toml", "[project]\nname = \"x\"\n"),
            ("libs/x/y/pyproject.toml", "[project]\nname = \"y\"\n"),
            ("libs/.z/pyproject.toml", "[project]\nname = \"z\"\n"),
        ];
        let cases: [(&str, &[&str]); 14] = [
            ("members = [\"libs/*\"]", &["", "libs/.z", "libs/x"]),
            (
                "members = [\"libs/**\"]",
                &["", "libs/.z", "libs/x", "libs/x/y"],
            ),
            (
                "members = [\"libs/**\"]\nexclude = [\"libs/x*\"]",
                &["", "libs/.z"],
            ),
            (
                "members = [\"libs/**\"]\nexclude = [\"libs/x\"]",
                &["", "libs/.z", "libs/x/y"],
            ),
            ("members = [\"**/y\", \"**/**/y\"]", &["", "libs/x/y"]),
            ("members = [\"libs/[!x]?\"]", &["", "libs/.z"]),
            ("members = [\"libs/[w-y]\"]", &["", "libs/x"]),
            ("members = [\"libs/{x,.z}\"]", &[""]),
            ("members = [\"./libs/none/../x/\", \".\"]", &["", "libs/x"]),
            (
                "members = [\"libs/x\", \"libs/x\", \"libs/none\"]",
                &["", "libs/x"],
            ),
            ("members = [\"libs/x\"]\nexclude = [\"./libs//x\"]", &[""]),
            ("members = [\"libs/x/pyproject.toml\"]", &[""]),
            ("members = [1, \"libs/x\"]", &["", "libs/x"]),
            ("", &[""]),
        ];
        let project = Project::new("patterns", &files);
        for (settings, expected) in cases {
            std::fs::write(project.0.join("pyproject.toml"), top(settings)).unwrap();
            assert_eq!(project.members(), expected, "{settings}");
        }
    }

    #[test]
    fn members_beside_and_above_the_root() {
        let above = Project::new("beside", &[("lib/pyproject.toml", A)]);
        let absolute = above.0.join("lib");
        let member = |settings: String| {
            let root = above.0.join("ws");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("pyproject.toml"), top(&settings)).unwrap();
            above.workspace("ws").unwrap().1
        };
        let expected = ["lib pkg-a", "ws top"];
        assert_eq!(member("members = [\"../lib\"]".to_owned()), expected);
        assert_eq!(
            member("members = [\"../l*\"]\nexclude = [\"../a*\"]".to_owned()),
            expected
        );
        assert_eq!(
            member("members = [\"../*\"]\nexclude = [\"../l*\"]".to_owned()),
            ["ws top"]
        );
        let absolute = toml::Value::from(absolute.to_str().unwrap());
        assert_eq!(member(format!("members = [{absolute}]")), expected);
    }

    #[test]
    fn faults_uv_stops_at() {
        let project = Project::new(
            "faults",
            &[
                ("pyproject.toml", &top("members = [\"*\"]")),
                (".hidden/x.py", ""),
                ("a/pyproject.toml", A),
                ("again/pyproject.toml", "[project]\nname = \"pkg.a\"\n"),
                ("broken/pyproject.toml", "[project\n"),
                (
                    "nested/pyproject.toml",
                    &format!("{B}[tool.uv.workspace]\n"),
                ),
                ("old/setup.py", ""),
                ("unnamed/pyproject.toml", "[project]\nversion = \"1\"\n"),
            ],
        );
        std::fs::create_dir_all(project.0.join("empty/below")).unwrap();
        let (_, members, faults) = project.workspace("").unwrap();
        assert_eq!(members, [" top", "a pkg-a", "again pkg-a", "nested b"]);
        let shown = |dir: &str| project.0.join(dir).display().to_string();
        let manifest = |dir: &str| {
            project
                .0
                .join(dir)
                .join("pyproject.toml")
                .display()
                .to_string()
        };
        let faults: Vec<String> = faults.iter().map(Fault::to_string).collect();
        let expected = [
            format!(
                "cannot read {}: unclosed table, expected `]`",
                manifest("broken")
            ),
            format!(
                "the workspace member {} has a `[tool.uv.workspace]` table of its own",
                shown("nested")
            ),
            format!(
                "the workspace member {} has no `pyproject.toml`",
                shown("old")
            ),
            format!(
                "{} has no `[project]` table with a `name`",
                manifest("unnamed")
            ),
            format!(
                "two workspace members are named `pkg-a`: {} and {}",
                shown("a"),
                shown("again")
            ),
        ];
        assert_eq!(faults, expected);
    }

    #[test]
    fn a_directory_with_ignored_files_alone_is_passed_over() {
        let project = Project::new(
            "ignored",
            &[
                ("pyproject.toml", &top("members = [\"packages/*\"]")),
                (".ignore", "__pycache__\n"),
                ("packages/old/__pycache__/x.pyc", ""),
            ],
        );
        assert_eq!(project.members(), [""]);
    }

    #[test]
    fn a_file_that_decides_and_cannot_be_read_is_an_error() {
        let project = Project::new(
            "errors",
            &[
                ("pyproject.toml", &top("members = [\"a**\"]")),
                ("a/pyproject.toml", A),
                ("b/pyproject.toml", "= 1\n"),
            ],
        );
        for (settings, start, expected) in [
            (
                "members = [\"a**\"]",
                "a",
                "the workspace pattern `a**` is invalid: recursive wildcards must form a single \
                 path component",
            ),
            (
                "members = [\"a\"]\nexclude = [\"[\"]",
                "a",
                "the workspace pattern `[` is invalid: invalid range pattern",
            ),
        ] {
            std::fs::write(project.0.join("pyproject.toml"), top(settings)).unwrap();
            for start in ["", start] {
                let fault = discover(&project.0.join(start)).unwrap_err();
                assert_eq!(fault.to_string(), expected);
            }
        }
        let fault = discover(&project.0.join("b")).unwrap_err();
        assert!(matches!(fault, Fault::Unreadable { .. }), "{fault}");
        std::fs::write(project.0.join("pyproject.toml"), "= 1\n").unwrap();
        let fault = discover(&project.0.join("a")).unwrap_err();
        assert!(matches!(fault, Fault::Unreadable { .. }), "{fault}");
    }

    #[cfg(unix)]
    #[test]
    fn two_stars_follow_no_link() {
        let project = Project::new(
            "links",
            &[
                ("pyproject.toml", &top("members = [\"packages/**\"]")),
                ("packages/a/pyproject.toml", A),
                ("elsewhere/pyproject.toml", B),
                (
                    "elsewhere/below/pyproject.toml",
                    "[project]\nname = \"c\"\n",
                ),
            ],
        );
        let link = |target: &str, at: &str| {
            std::os::unix::fs::symlink(target, project.0.join(at)).unwrap();
        };
        link("../elsewhere", "packages/link");
        link("nowhere", "packages/dead");
        assert_eq!(project.members(), ["", "packages/a", "packages/link"]);
        link("..", "elsewhere/up");
        let settings = top("members = [\"packages/**/below\"]");
        std::fs::write(project.0.join("pyproject.toml"), settings).unwrap();
        assert_eq!(project.members(), [""]);
        let settings = top("members = [\"packages/*/below\"]");
        std::fs::write(project.0.join("pyproject.toml"), settings).unwrap();
        assert_eq!(project.members(), ["", "packages/link/below"]);
    }
}
