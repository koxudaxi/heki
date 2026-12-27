//! What the `testpaths` of pytest name: whether an entry finds anything, as
//! `glob.glob(entry, recursive=True)` of Python tells it to pytest, and which files are below what
//! it finds.

use ::glob::{MatchOptions, Pattern};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf, is_separator};

/// How many paths the lookup of one entry reads. Only a `**` that finds nothing in a large tree
/// gets there.
const MOST_PATHS: usize = 20_000;

/// What a project holds, as the lookup of its `testpaths` asks for it: [`Disk`], or another state
/// of the project, such as a commit. Where a symbolic link leads is asked of the disk in every
/// state.
pub trait ProjectFiles {
    /// The paths of what the directory `dir` holds, none when it cannot be read.
    fn entries(&self, dir: &Path) -> BTreeSet<PathBuf>;
    fn is_dir(&self, path: &Path) -> bool;
    fn is_file(&self, path: &Path) -> bool;
    fn exists(&self, path: &Path) -> bool;
}

/// The files the disk has when it is asked.
pub struct Disk;

impl ProjectFiles for Disk {
    fn entries(&self, dir: &Path) -> BTreeSet<PathBuf> {
        let entries = dir.read_dir().into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).collect()
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    /// A link that leads nowhere exists too: `glob` of Python finds it.
    fn exists(&self, path: &Path) -> bool {
        path.symlink_metadata().is_ok()
    }
}

/// One component of an entry.
#[derive(Debug, Clone)]
enum Part {
    /// A name without `*`, `?` and `[`, which the file system looks up.
    Name(String),
    /// `**`: any number of directories, none of them hidden.
    AnyDepth,
    Glob(Pattern),
}

impl Part {
    fn of(name: &str) -> Self {
        if name == "**" {
            return Self::AnyDepth;
        }
        // Several `*` beside other characters mean one to Python and are an error to the crate.
        let mut pattern = name.to_owned();
        while pattern.contains("**") {
            pattern = pattern.replace("**", "*");
        }
        match Pattern::new(&pattern) {
            Ok(pattern) if name.contains(['*', '?', '[']) => Self::Glob(pattern),
            _ => Self::Name(name.to_owned()),
        }
    }

    /// Whether the component matches the name of one path, character by character.
    fn matches(&self, name: &str) -> bool {
        let options = MatchOptions {
            case_sensitive: !cfg!(windows),
            ..MatchOptions::new()
        };
        match self {
            Self::Name(own) => own == name || cfg!(windows) && own.eq_ignore_ascii_case(name),
            Self::AnyDepth => !name.starts_with('.'),
            Self::Glob(pattern) => {
                (pattern.as_str().starts_with('.') || !name.starts_with('.'))
                    && pattern.matches_with(name, options)
            }
        }
    }
}

/// An entry of `testpaths`. Its last part is never [`Part::AnyDepth`].
#[derive(Debug, Clone)]
pub(super) struct Entry {
    parts: Vec<Part>,
    /// Whether it finds directories only, as with a separator at its end.
    directories_only: bool,
}

/// How far an entry is matched at a path: the indexes of the parts that come next. The number of
/// parts stands for the end, where the entry matches the path.
type Reached = BTreeSet<usize>;

impl Entry {
    pub(super) fn of(entry: &str) -> Self {
        let mut parts: Vec<Part> = (Path::new(entry).components())
            .filter(|component| *component != Component::CurDir)
            .map(|component| Part::of(&component.as_os_str().to_string_lossy()))
            .collect();
        parts.dedup_by(|a, b| matches!((a, b), (Part::AnyDepth, Part::AnyDepth)));
        let mut directories_only = entry.ends_with(is_separator);
        // pytest takes everything below a directory: `suite/**` says what `suite/` says, and `**`
        // what `*` says.
        if let Some(Part::AnyDepth) = parts.last() {
            parts.pop();
            if parts.is_empty() {
                parts.push(Part::of("*"));
            } else {
                directories_only = true;
            }
        }
        Self {
            parts,
            directories_only,
        }
    }

    /// How far the entry is matched at the path `name` in a directory where it is at `reached`.
    fn step(&self, reached: &Reached, name: &str) -> Reached {
        let mut next = Reached::new();
        for &at in reached {
            let any_depth = matches!(self.parts.get(at), Some(Part::AnyDepth));
            if any_depth && Part::AnyDepth.matches(name) {
                next.insert(at);
            }
            // `**` may stand for no directory.
            let at = at + usize::from(any_depth);
            if self.parts.get(at).is_some_and(|part| part.matches(name)) {
                next.insert(at + 1);
            }
        }
        next
    }

    fn finds_at(&self, reached: &Reached, is_dir: impl FnOnce() -> bool) -> bool {
        reached.contains(&self.parts.len()) && (!self.directories_only || is_dir())
    }

    /// Whether the entry finds the file `rel_path` (POSIX, relative to the project root) or a
    /// directory above it.
    pub(super) fn holds(&self, rel_path: &str) -> bool {
        let mut reached = Reached::from([0]);
        let mut names = rel_path.split('/').peekable();
        while let Some(name) = names.next() {
            reached = self.step(&reached, name);
            if self.finds_at(&reached, || names.peek().is_some()) {
                return true;
            }
        }
        false
    }

    /// Whether the entry finds nothing in `files` from `root`. `false` does not prove that it
    /// finds something: the lookup ends undecided after [`MOST_PATHS`].
    pub(super) fn finds_nothing(&self, root: &Path, files: &dyn ProjectFiles) -> bool {
        self.finds_nothing_within(MOST_PATHS, root, files)
    }

    fn finds_nothing_within(
        &self,
        mut paths_left: usize,
        root: &Path,
        files: &dyn ProjectFiles,
    ) -> bool {
        let mut links = HashSet::new();
        // The nearest first, each directory once.
        let mut directories = VecDeque::from([(root.to_path_buf(), Reached::from([0]))]);
        while let Some((dir, reached)) = directories.pop_front() {
            for (name, path) in self.candidates(&dir, &reached, files) {
                if paths_left == 0 {
                    return false;
                }
                paths_left -= 1;
                let reached = self.step(&reached, &name);
                if self.finds_at(&reached, || files.is_dir(&path)) {
                    return false;
                }
                // A link to a directory above it leads around: the second time says nothing new.
                let mut leads_on = || {
                    let target = path.is_symlink().then(|| path.canonicalize());
                    target.is_none_or(|to| to.is_ok_and(|to| links.insert((to, reached.clone()))))
                };
                if !reached.is_empty() && files.is_dir(&path) && leads_on() {
                    directories.push_back((path, reached));
                }
            }
        }
        true
    }

    /// The paths in `dir` that the next parts of the entry may match, by name. A name is looked
    /// up, as no directory lists `..`, and `dir` is listed for the other parts only.
    fn candidates(
        &self,
        dir: &Path,
        reached: &Reached,
        files: &dyn ProjectFiles,
    ) -> BTreeMap<String, PathBuf> {
        let mut found = BTreeMap::new();
        let mut listed = false;
        for part in reached.iter().filter_map(|at| self.parts.get(*at)) {
            if let Part::Name(name) = part {
                let path = Some(dir.join(name)).filter(|path| files.exists(path));
                found.extend(path.map(|path| (name.clone(), path)));
            } else if !std::mem::replace(&mut listed, true) {
                found.extend(files.entries(dir).into_iter().filter_map(|path| {
                    let name = path.file_name()?.to_string_lossy().into_owned();
                    Some((name, path))
                }));
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Whether `entry` finds something on the disk.
    fn finds(root: &Path, entry: &str) -> bool {
        !Entry::of(entry).finds_nothing(root, &Disk)
    }

    /// A folder of its own holding `files`.
    fn tree(name: &str, files: &[&str]) -> PathBuf {
        let folder = format!("heki_testpaths_{name}_{}", std::process::id());
        let root = std::env::temp_dir().join(folder);
        for file in files {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        root
    }

    #[test]
    fn entries_find_what_the_glob_of_python_finds() {
        let files = [
            "tests/unit/test_a.py",
            "src/app/tests/test_b.py",
            ".hidden/checks/test_c.py",
            "x{y}/test_d.py",
            "suite-é/test_e.py",
            "memo.txt",
        ];
        let root = tree("glob", &files);
        for (entry, expected) in [
            ("tests", true),
            ("nope", false),
            ("tests/unit/test_a.py", true),
            ("tests/./unit", true),
            ("src/../tests", true),
            ("tests/nope", false),
            ("te*", true),
            ("no*", false),
            ("?ests", true),
            ("[st]ests", true),
            ("[!st]ests", false),
            ("src/*/tests", true),
            ("src/*/nope", false),
            ("tests/*/*/*", false),
            ("tests/unit/test_a.py/*", false),
            ("**/tests", true),
            ("**/nope", false),
            ("**/**/test_b.py", true),
            ("**/tests/**/*_b.py", true),
            ("tests/**", true),
            ("nope/**", false),
            ("tests/unit/test_a.py/**", false),
            ("**", true),
            ("tests/**/**", true),
            ("te**s", true),
            ("src/a**p/tests", true),
            // A separator at the end finds directories only.
            ("tests/", true),
            ("tes*/", true),
            ("memo.txt", true),
            ("memo.txt/", false),
            ("memo*", true),
            ("memo*/", false),
            ("memo.txt/**/", false),
            ("**/memo*/", false),
            // A pattern matches characters, whatever bytes they take.
            ("suite-?", true),
            ("suite-??", false),
            ("suite-[é]", true),
            ("suite-[!é]", false),
            // A name with a leading dot is found only by a pattern with one.
            ("*/checks", false),
            ("**/checks", false),
            (".*/checks", true),
            (".hidden/checks", true),
            // Braces are part of the name.
            ("{tests,src}", false),
            ("{tests,src}*", false),
            ("x{y}*", true),
            ("x[{]y[}]", true),
            ("x[!{]y}", false),
            // A class that is not closed is a name.
            ("a[", false),
        ] {
            assert_eq!(finds(&root, entry), expected, "{entry}");
        }
        let absolute = root.join("tests").to_string_lossy().into_owned();
        assert!(finds(Path::new("elsewhere"), &absolute));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_entry_holds_what_is_below_what_it_finds() {
        for (entry, path, expected) in [
            ("suite", "suite/check_a.py", true),
            ("suite", "app/suite/check_a.py", false),
            ("suite/", "suite/check_a.py", true),
            ("suite/check_a.py", "suite/check_a.py", true),
            ("suite/check_a.py/", "suite/check_a.py", false),
            ("suite/*.py/", "suite/check_a.py", false),
            ("suite/**", "suite/deep/check_a.py", true),
            ("**", "check_a.py", true),
            ("**/suite", "app/web/suite/check_a.py", true),
            ("**/suite", ".tools/suite/check_a.py", false),
            ("src/*/tests", "src/app/tests/check_a.py", true),
            ("src/*/tests", "src/app/web/tests/check_a.py", false),
            ("suite-?", "suite-é/check_a.py", true),
            ("suite-?", "suite-éé/check_a.py", false),
            ("{a,b}", "a/check_a.py", false),
            ("{a,b}", "{a,b}/check_a.py", true),
            ("[{]suite", "{suite/check_a.py", true),
            ("[{]suite", "suite/check_a.py", false),
        ] {
            assert_eq!(Entry::of(entry).holds(path), expected, "{entry} {path}");
        }
    }

    /// The files of a project that no disk has, and the directories a lookup lists.
    struct Listed {
        files: &'static [&'static str],
        read: RefCell<Vec<PathBuf>>,
    }

    impl ProjectFiles for Listed {
        fn entries(&self, dir: &Path) -> BTreeSet<PathBuf> {
            self.read.borrow_mut().push(dir.to_owned());
            let below =
                (self.files.iter()).filter_map(|file| Path::new(file).strip_prefix(dir).ok());
            (below.filter_map(|path| path.components().next()))
                .map(|name| dir.join(name))
                .collect()
        }

        fn is_dir(&self, path: &Path) -> bool {
            self.exists(path) && !self.is_file(path)
        }

        fn is_file(&self, path: &Path) -> bool {
            self.files.iter().any(|file| Path::new(file) == path)
        }

        fn exists(&self, path: &Path) -> bool {
            self.files
                .iter()
                .any(|file| Path::new(file).starts_with(path))
        }
    }

    #[test]
    fn a_lookup_lists_each_directory_once_and_gives_up_undecided() {
        let project = Listed {
            files: &["p/a/b/suite", "p/a/c/d", "p/e"],
            read: RefCell::default(),
        };
        let root = Path::new("p");
        let entry = Entry::of("**/*/nope");
        assert!(entry.finds_nothing(root, &project));
        let once = ["p", "p/a", "p/a/b", "p/a/c"].map(PathBuf::from);
        assert_eq!(project.read.take(), once);
        // Six paths are below the root, `p/a/b/suite` the fifth.
        let entry = Entry::of("**/suite");
        assert!(!entry.finds_nothing_within(5, root, &project));
        // The lookup of an entry that finds nothing says so only when it saw all six.
        let entry = Entry::of("**/nope");
        for (paths, expected) in [(5, false), (6, true)] {
            assert_eq!(
                entry.finds_nothing_within(paths, root, &project),
                expected,
                "{paths}"
            );
        }
        // A name is looked up without a list.
        project.read.take();
        assert!(!Entry::of("a/c/d").finds_nothing(root, &project));
        assert!(project.read.take().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_once() {
        use std::os::unix::fs::symlink;
        let root = tree("links", &["real/deep/test_a.py"]);
        symlink(&root, root.join("real/around")).unwrap();
        symlink(root.join("nothing"), root.join("gone")).unwrap();
        for (entry, expected) in [
            ("**/nope", false),
            ("real/around/real/deep", true),
            ("**/around/**/deep", true),
            // `glob` tells a link that leads nowhere too.
            ("gone", true),
            ("gone/**", false),
        ] {
            assert_eq!(finds(&root, entry), expected, "{entry}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
