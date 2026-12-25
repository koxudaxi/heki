//! Every file of this directory runs. Cargo builds a test binary again when a file it was built
//! from changes, but not when a file is added beside them.

#[path = "common/paths.rs"]
mod paths;

#[test]
fn the_test_binaries_were_built_from_every_file() {
    let mut files: Vec<String> = (std::fs::read_dir(paths::manifest_dir().join("tests")).unwrap())
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter_map(|file| file.strip_suffix(".rs").map(str::to_owned))
        .collect();
    files.sort();
    assert_eq!(
        super::TEST_FILES,
        files,
        "a file came or went after the build: `touch crates/heki_test_files/src/lib.rs` and run the tests again"
    );
}
