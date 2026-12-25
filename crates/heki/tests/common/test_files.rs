//! Which files of this directory make up which test binary. The macro of `heki_test_files` reads
//! it when a part is built, and each part again when it runs, since Cargo does not build a part
//! again for a file that was added.

use std::collections::BTreeSet;
use std::path::Path;

/// The files that are modules of `part`, a test target of `package` (`crates/heki`). A file that
/// `Cargo.toml` names as a `[[test]]` is a binary of its own, and every other file belongs to one
/// of the targets named `part...`, so a new file runs without an entry in any list.
pub fn files_of(part: &str, package: &Path) -> Vec<String> {
    let manifest = std::fs::read_to_string(package.join("Cargo.toml")).unwrap();
    let targets = test_targets(&manifest);
    let parts: Vec<&str> = (targets.iter().copied())
        .filter(|target| target.starts_with("part"))
        .collect();
    let mut files: Vec<String> = test_names(&package.join("tests"), &targets)
        .into_iter()
        .filter(|file| !targets.contains(file.as_str()) && part_of(file, &parts) == part)
        .collect();
    files.sort();
    files
}

/// The names of the test files. As Cargo does, it passes over hidden files (an editor's lock).
fn test_names(tests: &Path, targets: &BTreeSet<&str>) -> Vec<String> {
    (std::fs::read_dir(tests).unwrap())
        .map(|entry| entry.unwrap())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            assert!(
                targets.contains(name.as_str()) || !entry.path().join("main.rs").exists(),
                "tests/{name}/main.rs runs in no test binary: move it to tests/{name}.rs, or name it in \
                 crates/heki/Cargo.toml as a `[[test]]` with its path"
            );
            (name.strip_suffix(".rs"))
                .filter(|file| !file.starts_with('.'))
                .map(str::to_owned)
        })
        .collect()
}

/// The names of the `[[test]]` tables, each on the line after its header.
fn test_targets(manifest: &str) -> BTreeSet<&str> {
    let lines: Vec<&str> = manifest.lines().collect();
    (lines.windows(2))
        .filter(|pair| pair[0] == "[[test]]")
        .map(|pair| {
            (pair[1].strip_prefix("name = \""))
                .and_then(|name| name.strip_suffix('"'))
                .expect("a `[[test]]` table starts with its name")
        })
        .collect()
}

/// By a hash of the name (FNV-1a), so a file keeps its part when others come and go.
fn part_of<'p>(file: &str, parts: &[&'p str]) -> &'p str {
    let hash = file.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    parts[usize::try_from(hash % parts.len() as u64).unwrap()]
}
