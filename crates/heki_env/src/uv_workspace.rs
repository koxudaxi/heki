//! uv's workspaces: the root above a directory and the packages its `[tool.uv.workspace]` table
//! takes in. The rules are those of uv 0.13 (`uv workspace list --paths`), read from its source:
//! the nearest `pyproject.toml` above a project decides alone, `exclude` wins over `members`, and
//! the patterns are those of the `glob` crate, compared with a path as uv writes it. uv is never
//! run.

use crate::{normalize_distribution, settings_files};
use ::glob::{MatchOptions, Pattern, PatternError};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::path::{Component, Path, PathBuf};
use toml::Value;

const MANIFEST: &str = "pyproject.toml";

/// The name in a pattern that stands for any number of directories.
const ANY_DEPTH: &str = "**";

/// A uv workspace ([`discover`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// The directory whose `pyproject.toml` holds the `[tool.uv.workspace]` table.
    pub root: PathBuf,
    /// The packages, by their directory, each once. The root is one when it has a `[project]` table.
    pub members: Vec<Member>,
    /// Each reason found for which uv refuses to work with the workspace. The members are those
    /// that could be read in spite of them. An empty list does not prove that uv accepts the
    /// workspace: it also validates versions, requirements and its other settings.
    pub faults: Vec<Fault>,
}

/// A package of a uv workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The directory of its `pyproject.toml`, without `.` and `..`. Links are resolved only where a
    /// `..` behind one leads elsewhere than the names say.
    pub root: PathBuf,
    /// Its `[project] name`, normalized ([`normalize_distribution`]).
    pub name: String,
}

/// Why uv refuses a workspace.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    /// A `pyproject.toml`, or a directory the patterns look into.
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
///
/// The patterns follow links as uv does, but each link once, so that one to a directory above it
/// ends the search. uv takes a link again on each way that leads to it, round a loop until the
/// system stops it, and refuses the packages it finds twice so. No fault tells of these.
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
        let patterns = Patterns::read(project, &manifest)?;
        return Ok(Some(Workspace::at(project, &manifest, &patterns, None)));
    }
    let Some(root) = projects.next().filter(|_| manifest.has_project()) else {
        return Ok(None);
    };
    let manifest = Manifest::read(root)?;
    if manifest.workspace().is_none() {
        return Ok(None);
    }
    let patterns = Patterns::read(root, &manifest)?;
    let at = || Workspace::at(root, &manifest, &patterns, Some(project));
    Ok(patterns.take_in(project).then(at))
}

impl Workspace {
    /// The workspace the `manifest` of the directory `root` declares, with the project the
    /// `patterns` were found to take in.
    fn at(root: &Path, manifest: &Manifest, patterns: &Patterns, project: Option<&Path>) -> Self {
        let mut workspace = Self {
            root: root.to_path_buf(),
            members: Vec::new(),
            faults: Vec::new(),
        };
        let mut found = patterns.directories(&mut workspace.faults);
        found.extend(project.map(Path::to_path_buf));
        if manifest.has_project() {
            workspace.add(root, manifest);
        }
        for dir in found {
            if dir == root && manifest.has_project() {
                continue;
            }
            let dir = resolved(dir);
            match Manifest::read(&dir) {
                Ok(manifest) if manifest.unmanaged() => {}
                Ok(manifest) => {
                    if dir != root && manifest.workspace().is_some() {
                        workspace.faults.push(Fault::Nested { dir: dir.clone() });
                    }
                    workspace.add(&dir, &manifest);
                }
                Err(_) if is_missing(&dir.join(MANIFEST)) => {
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
        // One directory by two spellings, as `../root` has for the root.
        workspace.members.dedup();
        workspace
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

/// Whether there is no `file`: one in a directory that lets nobody in may be there.
fn is_missing(file: &Path) -> bool {
    !settings_files::exists(file) && file.try_exists().is_ok()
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

/// The `members` and `exclude` of the workspace at `root`.
struct Patterns {
    root: PathBuf,
    members: Vec<Glob>,
    exclude: Vec<Glob>,
}

impl Patterns {
    fn read(root: &Path, manifest: &Manifest) -> Result<Self, Fault> {
        let list = |key: &str| -> Result<Vec<Glob>, Fault> {
            let patterns = manifest.workspace().and_then(|table| table.get(key));
            (patterns.and_then(Value::as_array).into_iter().flatten())
                .filter_map(Value::as_str)
                .map(|pattern| {
                    Glob::new(pattern).map_err(|e| Fault::Pattern {
                        pattern: pattern.to_owned(),
                        why: e.msg.to_owned(),
                    })
                })
                .collect()
        };
        Ok(Self {
            root: root.to_path_buf(),
            members: list("members")?,
            exclude: list("exclude")?,
        })
    }

    /// Whether `dir`, written as uv writes it, is a member. In a pattern of `members` a `*` stays
    /// within a name. In one of `exclude` it crosses separators: `old*` leaves out everything below
    /// `old` too.
    fn take_in(&self, dir: &Path) -> bool {
        self.any_names(&self.members, dir, true) && !self.any_names(&self.exclude, dir, false)
    }

    /// Whether one of the `globs` names `dir`.
    fn any_names(&self, globs: &[Glob], dir: &Path, require_literal_separator: bool) -> bool {
        let options = MatchOptions {
            require_literal_separator,
            ..MatchOptions::new()
        };
        (globs.iter()).any(|glob| {
            let written = match glob.top {
                Some(_) => Some(dir),
                None => dir.strip_prefix(&self.root).ok(),
            };
            written.is_some_and(|dir| glob.whole.matches_path_with(dir, options))
        })
    }

    /// The directories that are members, whether they hold a package or not, as uv writes them.
    fn directories(&self, faults: &mut Vec<Fault>) -> BTreeSet<PathBuf> {
        let mut found = BTreeSet::new();
        for glob in &self.members {
            found.append(&mut glob.search(&self.root, faults));
        }
        found.retain(|dir| !self.any_names(&self.exclude, dir, false));
        found
    }
}

/// `dir` without `..`: by its names alone, unless there is a link before a `..` and they lead
/// elsewhere.
fn resolved(dir: PathBuf) -> PathBuf {
    let plain = without_parents(&dir);
    if plain == dir || plain.canonicalize().ok() == dir.canonicalize().ok() {
        return plain;
    }
    dir.canonicalize().unwrap_or(plain)
}

/// A pattern of `members` or `exclude`, in the syntax of the `glob` crate: `*`, `?`, `[a-z]`,
/// `[!a-z]`, and `**` as a whole name for any number of directories. Braces and backslashes have
/// no meaning of their own.
struct Glob {
    /// Where an absolute pattern starts. Another one starts at the root of the workspace.
    top: Option<PathBuf>,
    /// The names of the pattern, each as one. A `..` is left at the start alone.
    names: Vec<Pattern>,
    whole: Pattern,
}

impl Glob {
    fn new(pattern: &str) -> Result<Self, PatternError> {
        let mut top = PathBuf::new();
        let mut names: Vec<&str> = Vec::new();
        for component in Path::new(pattern).components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir if names.last().is_some_and(|name| *name != "..") => {
                    names.pop();
                }
                Component::ParentDir => names.push(".."),
                Component::Normal(name) => names.extend(name.to_str()),
                Component::Prefix(_) | Component::RootDir => top.push(component),
            }
        }
        names.dedup_by(|name, before| *name == ANY_DEPTH && before == name);
        Ok(Self {
            whole: Pattern::new(&format!("{}{}", top.display(), names.join("/")))?,
            names: (names.into_iter().map(Pattern::new)).collect::<Result<_, _>>()?,
            top: Some(top).filter(|top| top.has_root()),
        })
    }

    /// The directories the pattern names from `root`, each written as the pattern spells it.
    fn search(&self, root: &Path, faults: &mut Vec<Fault>) -> BTreeSet<PathBuf> {
        let start = self.top.as_deref().unwrap_or(root).to_path_buf();
        let mut found = BTreeSet::new();
        let (mut searched, mut followed) = (BTreeSet::new(), BTreeSet::new());
        let mut todo = VecDeque::from([(start, self.names.as_slice())]);
        while let Some((dir, names)) = todo.pop_front() {
            let Some((name, rest)) = names.split_first() else {
                found.insert(dir);
                continue;
            };
            let any_depth = name.as_str() == ANY_DEPTH;
            if any_depth && !searched.insert((dir.clone(), names.len())) {
                continue;
            }
            if any_depth && !rest.is_empty() {
                todo.push_back((dir.clone(), rest));
            }
            let literal = !name.as_str().contains(['*', '?', '[']);
            let children = if literal {
                let child = dir.join(name.as_str());
                let link = child.is_symlink();
                Ok(child
                    .is_dir()
                    .then_some((child, link))
                    .into_iter()
                    .collect())
            } else {
                directories_in(&dir)
            };
            let children = children.unwrap_or_else(|e| {
                let (file, why) = (dir.clone(), e.to_string());
                let fault = Fault::Unreadable { file, why };
                if !faults.contains(&fault) {
                    faults.push(fault);
                }
                Vec::new()
            });
            // A name with a dot at its start also names these two, but not behind a `**`.
            let before = self.names[..self.names.len() - names.len()].last();
            let own = !literal && before.is_none_or(|before| before.as_str() != ANY_DEPTH);
            if own && name.as_str().starts_with('.') {
                for (own, child) in [(".", dir.clone()), ("..", dir.join(".."))] {
                    if name.matches(own) {
                        todo.push_back((child, rest));
                    }
                }
            }
            for (child, link) in children {
                let file = child.file_name().unwrap_or_default();
                if !literal && !any_depth && !file.to_str().is_some_and(|file| name.matches(file)) {
                    continue;
                }
                if any_depth && rest.is_empty() {
                    found.insert(child.clone());
                }
                let names = if any_depth { names } else { rest };
                // A link may lead to a directory above it, from where the search comes back.
                let place = || dir.canonicalize().unwrap_or_default().join(file);
                if !link || names.is_empty() || followed.insert((place(), names.len())) {
                    todo.push_back((child, names));
                }
            }
        }
        found
    }
}

/// The directories in `dir` and the links to one, by path, and whether each is a link.
fn directories_in(dir: &Path) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut found = Vec::new();
    for entry in dir.read_dir()? {
        let entry = entry?;
        let (path, kind) = (entry.path(), entry.file_type()?);
        if kind.is_dir() || kind.is_symlink() && path.is_dir() {
            found.push((path, kind.is_symlink()));
        }
    }
    found.sort();
    Ok(found)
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
        let stars = format!("members = [\"{}**\"]", "**/".repeat(50_000));
        let cases: [(&str, &[&str]); 18] = [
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
            (&stars, &["", "libs", "libs/.z", "libs/x", "libs/x/y"]),
            ("members = [\"libs/[!x]?\"]", &["", "libs/.z"]),
            ("members = [\"libs/.[!.]*\"]", &["", "libs/.z"]),
            ("members = [\"**/.*\"]", &["", "libs/.z"]),
            (
                "members = [\"**/*/**\"]",
                &["", "libs/.z", "libs/x", "libs/x/y"],
            ),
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
            member("members = [\"../*\"]\nexclude = [\"../l*\", \"../ws\"]".to_owned()),
            ["ws top"]
        );
        // An exclusion is compared with the path as it is written, from the root.
        let inner = above.0.join("ws/inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("pyproject.toml"), B).unwrap();
        for (exclude, expected) in [
            ("../*", &["ws top", "ws/inner b"][..]),
            ("*/lib", &["ws top", "ws/inner b"]),
            ("inner", &["lib pkg-a", "ws top"]),
        ] {
            let members = format!("members = [\"inner\", \"../lib\"]\nexclude = [\"{exclude}\"]");
            assert_eq!(member(members), expected, "{exclude}");
        }
        assert_eq!(
            member("members = [\"../ws/inner\"]".to_owned()),
            ["ws top", "ws/inner b"]
        );
        assert_eq!(above.workspace("ws/inner"), None);
        for twice in ["../w*", "inner/.*"] {
            member(format!("members = [\"{twice}\"]"));
            let (_, _, faults) = above.workspace("ws").unwrap();
            assert!(
                matches!(&faults[..], [Fault::SameName { name, .. }] if name == "top"),
                "{faults:?}"
            );
        }
        let [lib, inner] =
            [absolute, inner].map(|dir| toml::Value::from(dir.to_str().unwrap()).to_string());
        assert_eq!(member(format!("members = [{lib}]")), expected);
        let both = format!("members = [{lib}, \"inner\"]");
        member(both.clone());
        assert!(above.workspace("ws/inner").is_some());
        assert_eq!(member(format!("{both}\nexclude = [{inner}]")), expected);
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
                ("c/pyproject.toml", B),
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
            // The pattern is at fault also for a project that no pattern takes in.
            for start in ["", start, "c"] {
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
    fn links_are_followed_once() {
        let project = Project::new(
            "links",
            &[
                ("ws/packages/a/item/pyproject.toml", A),
                ("elsewhere/item/pyproject.toml", B),
                ("far/x.py", ""),
            ],
        );
        let link = |target: &str, at: &str| {
            std::os::unix::fs::symlink(target, project.0.join(at)).unwrap();
        };
        let set = |settings: &str| {
            std::fs::write(project.0.join("ws/pyproject.toml"), top(settings)).unwrap();
        };
        link("../../elsewhere", "ws/packages/link");
        link("nowhere", "ws/packages/dead");
        let linked = "ws/packages/link/item b";
        let all = ["ws top", "ws/packages/a/item pkg-a", linked];
        for pattern in ["packages/*/item", "packages/**/item"] {
            set(&format!("members = [\"{pattern}\"]"));
            // What the start is taken for is one of the members.
            for start in ["ws", "ws/packages/link/item"] {
                let (root, members, faults) = project.workspace(start).unwrap();
                assert_eq!((root.as_str(), faults), ("ws", Vec::new()));
                assert_eq!(members, all, "{pattern} {start}");
            }
        }
        // The names behind a link to a root do not say where its `..` leads.
        link("../ws", "far/root");
        set("members = [\"../elsewhere/item\"]");
        let found = discover(&project.0.join("far/root")).unwrap().unwrap();
        let item = project.0.join("elsewhere/item").canonicalize().unwrap();
        assert_eq!(found.members[0].root, item);

        link("..", "ws/packages/a/up");
        link("../../elsewhere", "ws/packages/second");
        set("members = [\"packages/**/item\"]");
        let (_, members, faults) = project.workspace("ws").unwrap();
        let twice = [
            "ws top",
            "ws/packages/a/item pkg-a",
            "ws/packages/a/up/a/item pkg-a",
            linked,
            "ws/packages/second/item b",
        ];
        assert_eq!(members, twice);
        assert_eq!(faults.len(), 2, "{faults:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_that_cannot_be_read_is_a_fault() {
        use std::os::unix::fs::PermissionsExt;
        let project = Project::new(
            "locked",
            &[
                ("pyproject.toml", &top("members = [\"*/*\", \"**/x\"]")),
                ("open/a/pyproject.toml", A),
                ("open/locked/pyproject.toml", B),
                ("shut/b/pyproject.toml", B),
            ],
        );
        let mode = |mode: u32| {
            for dir in ["open/locked", "shut"] {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(project.0.join(dir), mode).unwrap();
            }
        };
        mode(0);
        let (_, members, faults) = project.workspace("").unwrap();
        let all_is_open = project.0.join("shut").read_dir().is_ok();
        mode(0o755);
        // A process that reads every directory anyway (root) cannot see the fault.
        if !all_is_open {
            assert_eq!(members, [" top", "open/a pkg-a"]);
            let files = ["shut", "open/locked", "open/locked/pyproject.toml"];
            assert_eq!(faults.len(), files.len(), "{faults:?}");
            for (fault, file) in faults.iter().zip(files) {
                let start = format!("cannot read {}: ", project.0.join(file).display());
                assert!(fault.to_string().starts_with(&start), "{fault}");
            }
        }
    }
}
