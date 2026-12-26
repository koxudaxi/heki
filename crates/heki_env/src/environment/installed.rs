//! What the `*.dist-info` folders of an environment say about its packages, read as
//! `importlib.metadata` of CPython 3.11 to 3.15 reads them. Only folders ending in `.dist-info`
//! are known, which every installer has written for wheels and editable installs for years. A
//! `*.egg-info` beside the packages, an `.egg-link` and an egg are not read.

use super::Root;
use crate::declared::entry_point_target;
use crate::normalize_distribution;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// An entry point an installed distribution declares ([`entry_points`]). The one a
/// `pyproject.toml` declares is [`crate::EntryPoint`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryPoint {
    /// The distribution, by the name of its `*.dist-info` folder, normalized
    /// ([`normalize_distribution`]). Its `METADATA` is not read.
    pub distribution: String,
    pub name: String,
    /// The module it imports (`pkg.plugin` of `pkg.plugin:make`). Nothing proves that the module
    /// is there.
    pub module: String,
    /// The object it takes from that module (`make`, `Plugin.make`), `None` when it is the module.
    pub object: Option<String>,
}

/// The `*.dist-info` folders in `dir`, by name.
fn dist_info_folders(dir: &Path) -> Vec<(OsString, PathBuf)> {
    let mut folders: Vec<_> = (dir.read_dir().into_iter().flatten().flatten())
        .map(|entry| (entry.file_name(), entry.path()))
        .filter(|(name, _)| stem(&name.to_string_lossy()).is_some())
        .collect();
    folders.sort();
    folders
}

/// `Name-1.0` of `Name-1.0.dist-info`, in any case, as `importlib.metadata` takes it.
fn stem(folder: &str) -> Option<&str> {
    let (stem, suffix) = folder.rsplit_once('.')?;
    suffix.eq_ignore_ascii_case("dist-info").then_some(stem)
}

/// A hash over the names and the modification times of the `*.dist-info` folders, in the order
/// of the `roots`. It changes when an installer adds, removes or replaces a distribution, and it is
/// made to say cheaply that nothing was installed since.
///
/// It does not cover what changes without an installer: an edit in an installed module, a `.pth`
/// file, or a module without a distribution. A folder replaced by one of the same name within
/// the resolution of the file system's clock keeps its hash. The paths of the roots are not in
/// it, and two machines with the same packages have different hashes.
pub fn dist_info_fingerprint(roots: &[Root]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    for root in roots {
        let folders = dist_info_folders(&root.path);
        hasher.update(&(folders.len() as u64).to_le_bytes());
        for (name, path) in folders {
            let name = name.as_encoded_bytes();
            hasher.update(&(name.len() as u64).to_le_bytes());
            hasher.update(name);
            hasher.update(&modified(&path).to_le_bytes());
        }
    }
    hasher.finalize()
}

/// The modification time of `path` in nanoseconds from the epoch, the lowest number when the file
/// system does not say.
fn modified(path: &Path) -> i128 {
    let nanos = |d: std::time::Duration| i128::try_from(d.as_nanos()).unwrap_or(i128::MAX);
    match std::fs::metadata(path).and_then(|meta| meta.modified()) {
        Ok(time) => {
            (time.duration_since(UNIX_EPOCH)).map_or_else(|before| -nanos(before.duration()), nanos)
        }
        Err(_) => i128::MIN,
    }
}

/// The entry points of `group` (`pytest11`, `console_scripts`) the distributions installed in
/// `roots` declare, in the order of the roots, then of the folder names, then of the file. A
/// distribution in two roots counts in the first alone, as it does for Python, also when only the
/// second one has the group. In one root the first folder by name counts where Python takes the
/// one the file system lists first.
///
/// A line that is no `name = module:object` is left out. Python raises an error for it, 3.15
/// already for a query of another group. Extras behind the reference (`pkg:make [fast]`) are read
/// over.
pub fn entry_points(roots: &[Root], group: &str) -> Vec<EntryPoint> {
    let mut seen = BTreeSet::new();
    declared(roots, group, |distribution| {
        seen.insert(distribution.to_owned())
    })
}

/// [`entry_points`] with those of a distribution that a former one of its name hides from Python.
pub(crate) fn entry_points_of_all(roots: &[Root], group: &str) -> Vec<EntryPoint> {
    declared(roots, group, |_| true)
}

/// The entry points of `group` of the distributions that `counts` takes by their names.
fn declared(roots: &[Root], group: &str, mut counts: impl FnMut(&str) -> bool) -> Vec<EntryPoint> {
    let mut found = Vec::new();
    for root in roots {
        for (folder, path) in dist_info_folders(&root.path) {
            let folder = folder.to_string_lossy();
            let name = stem(&folder).and_then(|stem| stem.split('-').next());
            let distribution = normalize_distribution(name.unwrap_or_default());
            if !counts(&distribution) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path.join("entry_points.txt")) else {
                continue;
            };
            let points = (in_group(&text, group)).map(|(name, module, object)| EntryPoint {
                distribution: distribution.clone(),
                name,
                module,
                object,
            });
            found.extend(points);
        }
    }
    found
}

/// The name, module and object of each entry point in the section `group` of an
/// `entry_points.txt`.
fn in_group<'t>(
    text: &'t str,
    group: &'t str,
) -> impl Iterator<Item = (String, String, Option<String>)> + 't {
    let mut inside = false;
    (text.split(['\n', '\r']).map(str::trim))
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(move |line| {
            if line.starts_with('[') && line.ends_with(']') {
                inside = line.trim_matches(['[', ']']) == group;
                return None;
            }
            let (name, value) = line.split_once('=').filter(|_| inside)?;
            let (module, object) = reference(value.trim())?;
            Some((name.trim().to_owned(), module, object))
        })
}

/// The module and object of the reference `value`, `None` for one `importlib.metadata` refuses.
fn reference(value: &str) -> Option<(String, Option<String>)> {
    let dotted = |name: &str| (name.chars()).all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
    let (module, object) = entry_point_target(value)?;
    let complete = value.contains('[') == value.ends_with(']')
        && value.split('[').next()?.contains(':') == object.is_some();
    (complete && dotted(&module) && object.as_deref().is_none_or(dotted))
        .then_some((module, object))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_read_as_importlib_metadata_reads_them() {
        let cases = [
            ("pkg", Some(("pkg", None))),
            ("pkg.cli:main", Some(("pkg.cli", Some("main")))),
            ("pkg.cli : App.run", Some(("pkg.cli", Some("App.run")))),
            ("pkg:main [a, b]", Some(("pkg", Some("main")))),
            ("pkg [a]", Some(("pkg", None))),
            ("größe:é", Some(("größe", Some("é")))),
            ("a-b", None),
            ("pkg main", None),
            ("pkg:", None),
            ("pkg:a:b", None),
            ("pkg:main [a", None),
            ("pkg:main]", None),
            ("", None),
            (":main", None),
        ];
        for (value, expected) in cases {
            let expected = expected.map(|(m, o)| (m.to_owned(), o.map(str::to_owned)));
            assert_eq!(reference(value), expected, "{value:?}");
        }
    }

    #[test]
    fn sections_of_an_entry_points_file() {
        let text = "early = x\n[pytest11]\n# note\n  xdist = xdist.plugin  \r\n\
                    looponfail=xdist.looponfail:run\n[ pytest11 ]\nother = y\n\n[pytest11]\n\
                    broken\nbad = a-b\nlast = z = 1\nend = z\n[console_scripts]\ntool = t:main\n";
        let read = |group: &str| -> Vec<String> {
            (in_group(text, group))
                .map(|(name, module, object)| format!("{name} {module} {object:?}"))
                .collect()
        };
        assert_eq!(
            read("pytest11"),
            [
                "xdist xdist.plugin None",
                "looponfail xdist.looponfail Some(\"run\")",
                "end z None"
            ]
        );
        assert_eq!(read(" pytest11 "), ["other y None"]);
        assert_eq!(read("console_scripts"), ["tool t Some(\"main\")"]);
        assert!(read("gui_scripts").is_empty());
    }

    fn root(path: &Path) -> Root {
        Root {
            path: path.to_path_buf(),
            pth: None,
        }
    }

    fn install(site: &Path, folder: &str, entry_points: Option<&str>) {
        let folder = site.join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        if let Some(text) = entry_points {
            std::fs::write(folder.join("entry_points.txt"), text).unwrap();
        }
    }

    #[test]
    fn the_first_root_with_a_distribution_counts() {
        let dir = std::env::temp_dir().join(format!("heki_installed_{}", std::process::id()));
        let (one, two) = (dir.join("one"), dir.join("two"));
        install(
            &one,
            "Pytest_Foo-1.0.dist-info",
            Some("[pytest11]\nfoo = a\n"),
        );
        install(&one, "bar-1.0.dist-info", None);
        install(&one, "old-1.0.egg-info", Some("[pytest11]\nold = o\n"));
        install(
            &two,
            "pytest.foo-2.0.dist-info",
            Some("[pytest11]\nfoo = b\n"),
        );
        install(&two, "bar-2.0.dist-info", Some("[pytest11]\nbar = c\n"));
        install(&two, "baz-1.DIST-INFO", Some("[pytest11]\nbaz = d:e\n"));
        let roots = [root(&one), root(&two), root(&dir.join("missing"))];
        let expected = [
            ("pytest-foo", "foo", "a", None),
            ("baz", "baz", "d", Some("e")),
        ];
        assert_eq!(
            entry_points(&roots, "pytest11"),
            expected.map(|(distribution, name, module, object)| EntryPoint {
                distribution: distribution.to_owned(),
                name: name.to_owned(),
                module: module.to_owned(),
                object: object.map(str::to_owned),
            })
        );

        let all = crate::pytest_plugins::pytest_entry_points(&roots);
        let modules: Vec<&str> = all.iter().map(|p| p.module.as_str()).collect();
        assert_eq!(modules, ["a", "c", "d", "b"]);

        let before = dist_info_fingerprint(&roots);
        assert_eq!(dist_info_fingerprint(&roots), before);
        let turned = [root(&two), root(&one), root(&dir.join("missing"))];
        assert_ne!(dist_info_fingerprint(&turned), before);
        std::fs::write(one.join("module.py"), "").unwrap();
        assert_eq!(dist_info_fingerprint(&roots), before);
        install(&one, "new-1.0.dist-info", None);
        let added = dist_info_fingerprint(&roots);
        assert_ne!(added, before);
        std::fs::remove_dir(one.join("new-1.0.dist-info")).unwrap();
        assert_eq!(dist_info_fingerprint(&roots), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_replaced_folder_changes_the_fingerprint() {
        let dir = std::env::temp_dir().join(format!("heki_replaced_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |secs: i64| {
            // A file stands in for the folder: Windows opens no folder to set its time.
            let folder = std::fs::File::create(dir.join("a-1.dist-info")).unwrap();
            let offset = std::time::Duration::from_secs(secs.unsigned_abs());
            let time = if secs < 0 {
                UNIX_EPOCH - offset
            } else {
                UNIX_EPOCH + offset
            };
            folder.set_modified(time).unwrap();
            dist_info_fingerprint(&[root(&dir)])
        };
        let hashes = [at(1_000_000_000), at(1_000_000_001), at(-5), at(5)];
        assert_eq!(
            BTreeSet::from(hashes.map(|h| h.to_hex().to_string())).len(),
            4
        );
        assert_eq!(at(1_000_000_000), hashes[0]);
        assert_eq!(modified(&dir.join("missing")), i128::MIN);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
