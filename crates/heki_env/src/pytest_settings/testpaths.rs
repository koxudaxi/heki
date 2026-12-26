//! Whether a `testpaths` entry finds anything, as `glob.glob(entry, recursive=True)` of Python
//! tells it to pytest.

use globset::{GlobBuilder, GlobMatcher};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

/// How many directory entries one lookup reads. Only a `**` that finds nothing in a large tree
/// gets there.
const MOST_ENTRIES: usize = 20_000;

/// One component of an entry.
enum Part {
    /// A name without `*`, `?` and `[`: whatever the file system finds under it.
    Name(OsString),
    /// `**`: any number of directories, none of them hidden.
    AnyDepth,
    Glob {
        names: GlobMatcher,
        hidden: bool,
    },
}

impl Part {
    fn of(component: &OsStr) -> Self {
        let name = component.to_string_lossy();
        if name == "**" {
            return Self::AnyDepth;
        }
        let glob = name.contains(['*', '?', '[']).then(|| {
            // Braces mean nothing to Python.
            let text = name.replace('{', "[{]").replace('}', "[}]");
            GlobBuilder::new(&text)
                .backslash_escape(false)
                .case_insensitive(cfg!(windows))
                .build()
        });
        match glob {
            Some(Ok(glob)) => Self::Glob {
                names: glob.compile_matcher(),
                hidden: name.starts_with('.'),
            },
            _ => Self::Name(component.to_owned()),
        }
    }
}

/// Whether `entry` finds a file or a directory from `folder`. `true` too when the lookup stops at
/// [`MOST_ENTRIES`] without an answer.
pub(super) fn finds(folder: &Path, entry: &str) -> bool {
    let mut parts: Vec<Part> = (Path::new(entry).components())
        .filter(|c| *c != Component::CurDir)
        .map(|c| Part::of(c.as_os_str()))
        .collect();
    parts.dedup_by(|a, b| matches!((a, b), (Part::AnyDepth, Part::AnyDepth)));
    let mut lookup = Lookup {
        entries_left: MOST_ENTRIES,
        links: HashSet::new(),
    };
    lookup.finds(folder, &parts)
}

struct Lookup {
    entries_left: usize,
    /// The links followed, by the directory each leads to and the number of parts left there: a
    /// link to a directory above it leads around once.
    links: HashSet<(PathBuf, usize)>,
}

impl Lookup {
    fn finds(&mut self, place: &Path, parts: &[Part]) -> bool {
        let Some((part, rest)) = parts.split_first() else {
            return true;
        };
        let (names, hidden) = match part {
            Part::Name(name) => {
                let next = place.join(name);
                return next.symlink_metadata().is_ok() && self.finds(&next, rest);
            }
            Part::AnyDepth if rest.is_empty() => return place.is_dir(),
            Part::AnyDepth if self.finds(place, rest) => return true,
            Part::AnyDepth => (None, false),
            Part::Glob { names, hidden } => (Some(names), *hidden),
        };
        let Ok(entries) = std::fs::read_dir(place) else {
            return false;
        };
        for entry in entries.flatten() {
            if self.entries_left == 0 {
                return true;
            }
            self.entries_left -= 1;
            let name = entry.file_name();
            if !hidden && name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let found = match names {
                Some(names) => names.is_match(&name) && self.finds(&entry.path(), rest),
                None => self.enters(&entry, parts.len()) && self.finds(&entry.path(), parts),
            };
            if found {
                return true;
            }
        }
        false
    }

    /// Whether `**` goes on in `entry`: a directory, or a link to one it did not follow yet.
    fn enters(&mut self, entry: &std::fs::DirEntry, parts_left: usize) -> bool {
        match entry.file_type() {
            Ok(kind) if kind.is_symlink() => {
                let target = std::fs::canonicalize(entry.path());
                target.is_ok_and(|dir| dir.is_dir() && self.links.insert((dir, parts_left)))
            }
            kind => kind.is_ok_and(|kind| kind.is_dir()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            // A name with a leading dot is found only by a pattern with one.
            ("*/checks", false),
            ("**/checks", false),
            (".*/checks", true),
            (".hidden/checks", true),
            // Braces are part of the name.
            ("{tests,src}", false),
            ("{tests,src}*", false),
            ("x{y}*", true),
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
    fn a_lookup_that_reads_too_many_entries_counts_as_found() {
        let root = tree("bound", &["a/1", "a/2", "a/3"]);
        let parts = [Part::of(OsStr::new("a")), Part::of(OsStr::new("*.py"))];
        for (entries_left, expected) in [(2, true), (3, false)] {
            let links = HashSet::new();
            let mut lookup = Lookup {
                entries_left,
                links,
            };
            assert_eq!(lookup.finds(&root, &parts), expected, "{entries_left}");
        }
        std::fs::remove_dir_all(&root).unwrap();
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
