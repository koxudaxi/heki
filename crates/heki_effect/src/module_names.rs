//! Which file defines a module, where several files of a project have one module name.

use crate::{FileSummary, is_stub};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::collections::hash_map::Entry;
use std::path::Path;

/// The rank of `path` among the files of its module name, the greatest defining the module: an
/// implementation before its `.pyi` stub, a package (`pkg/__init__.py`) before a module file of
/// the same name (`pkg.py`, which Python never imports next to it), then the greater path.
fn rank(path: &Path) -> (bool, bool, &Path) {
    let package = path.file_stem().is_some_and(|s| s == "__init__");
    (!is_stub(path), package, path)
}

/// Whether the file at `path` defines the module that the one at `other` has the name of too.
pub(crate) fn outranks(path: &Path, other: &Path) -> bool {
    rank(path) > rank(other)
}

/// `files` with the one that defines a module after the others of its name, for a table by module
/// name that keeps the last it is given.
pub fn owners_last<T>(files: &mut [T], path: impl Fn(&T) -> &Path) {
    files.sort_by(|a, b| rank(path(a)).cmp(&rank(path(b))));
}

/// Of each module name, the file that defines the module, whatever order the files come in: full
/// and incremental analysis find the same one.
pub struct ModuleNames<'a, F> {
    owners: FxHashMap<&'a str, (&'a Path, F)>,
    shared: FxHashSet<&'a str>,
}

impl<'a, F> ModuleNames<'a, F> {
    /// The names of `files`: of each, its module name, its path, and what stands for it here.
    pub fn of(files: impl IntoIterator<Item = (&'a str, &'a Path, F)>) -> Self {
        let mut owners = FxHashMap::default();
        let mut shared = FxHashSet::default();
        for (name, path, file) in files {
            match owners.entry(name) {
                Entry::Vacant(owner) => {
                    owner.insert((path, file));
                }
                Entry::Occupied(mut owner) => {
                    shared.insert(name);
                    if outranks(path, owner.get().0) {
                        owner.insert((path, file));
                    }
                }
            }
        }
        Self { owners, shared }
    }

    /// What stands for the file that defines the module `name`.
    pub fn owner(&self, name: &str) -> Option<&F> {
        self.owners.get(name).map(|(_, file)| file)
    }

    /// The names several files have, a stub beside its module among them.
    pub fn shared(&self) -> &FxHashSet<&'a str> {
        &self.shared
    }

    /// Each name with the file that defines its module.
    pub fn into_owners(self) -> impl Iterator<Item = (&'a str, F)> {
        (self.owners.into_iter()).map(|(name, (_, file))| (name, file))
    }
}

/// Each name that modules of several source roots have among `files`, each with its module: the
/// file that defines the module here and the first one of another root, `root` being the source
/// root of a file. Python imports the one whose root its path names first; a stub, which it never
/// runs, is none of them.
pub fn names_between_roots<'a, R: PartialEq>(
    files: &[(&'a Path, &'a str)],
    root: impl Fn(&Path) -> R,
) -> BTreeMap<&'a str, [&'a Path; 2]> {
    let names = ModuleNames::of(files.iter().map(|&(path, name)| (name, path, path)));
    let mut between = BTreeMap::new();
    let runs = |(path, _): &&(&Path, &str)| !is_stub(path);
    for &(path, name) in files
        .iter()
        .filter(runs)
        .filter(|(_, n)| names.shared.contains(n))
    {
        let owner = names.owners[name].0;
        if root(path) != root(owner) {
            between.entry(name).or_insert([owner, path]);
        }
    }
    between
}

impl<'a> ModuleNames<'a, &'a FileSummary> {
    pub(crate) fn of_summaries(files: impl IntoIterator<Item = &'a FileSummary>) -> Self {
        let files = files.into_iter();
        Self::of(files.map(|file| (file.module_name.as_str(), file.path.as_path(), file)))
    }
}

#[cfg(test)]
mod tests {
    use super::{ModuleNames, owners_last};
    use std::path::Path;

    /// The files of one module name, each defining the module when those after it are gone.
    const RANKED: [&str; 5] = [
        "b/app/__init__.py",
        "a/app/__init__.py",
        "b/app.py",
        "a/app/__init__.pyi",
        "b/app.pyi",
    ];

    #[test]
    fn one_file_defines_a_module_whatever_order_they_come_in() {
        for from in 0..RANKED.len() {
            let mut files = RANKED[from..].to_vec();
            for _ in 0..files.len() {
                files.rotate_left(1);
                let named = files.iter().map(|&path| ("app", Path::new(path), path));
                let names = ModuleNames::of(named.chain([("other", Path::new("other.py"), "")]));
                assert_eq!(names.owner("app"), Some(&RANKED[from]));
                assert_eq!(names.shared().contains("app"), files.len() > 1);
                assert!(!names.shared().contains("other"));

                let mut last = files.clone();
                owners_last(&mut last, |path| Path::new(path));
                assert!(last.iter().rev().eq(&RANKED[from..]));
            }
        }
    }
}
