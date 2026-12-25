//! The files of `crates/heki/tests` as modules of a few test binaries. By itself Cargo makes a
//! binary of each file: hundreds of them take twice as long to build, and make the archive that
//! the test jobs of CI download twice as large.

use proc_macro::TokenStream;
use std::collections::BTreeSet;
use std::path::Path;

/// `test_files!()` in the root of a test target named `part...`: its share of the test files as
/// modules, and `TEST_FILES`, the names of all of them. A file that `Cargo.toml` names as a
/// `[[test]]` is a binary of its own, and every other file belongs to one of the parts that
/// `Cargo.toml` names, so a new file runs without an entry in any list.
#[proc_macro]
pub fn test_files(_: TokenStream) -> TokenStream {
    let package = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let files = test_files_of(Path::new(&package));
    let manifest = std::fs::read_to_string(Path::new(&package).join("Cargo.toml")).unwrap();
    let targets = test_targets(&manifest);
    let parts: Vec<&str> = (targets.iter().copied())
        .filter(|target| target.starts_with("part"))
        .collect();
    let root = std::env::var("CARGO_CRATE_NAME").unwrap();
    let modules: String = (files.iter())
        .filter(|file| !targets.contains(file.as_str()) && part_of(file, &parts) == root)
        .map(|file| format!("#[path = \"{file}.rs\"] mod {file};\n"))
        .collect();
    format!("{modules}#[allow(dead_code)] const TEST_FILES: &[&str] = &{files:?};")
        .parse()
        .unwrap()
}

fn test_files_of(package: &Path) -> Vec<String> {
    let mut files: Vec<String> = (std::fs::read_dir(package.join("tests")).unwrap())
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter_map(|file| file.strip_suffix(".rs").map(str::to_owned))
        .collect();
    files.sort();
    files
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
