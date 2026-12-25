//! The files of `crates/heki/tests` as modules of a few test binaries. By itself Cargo makes a
//! binary of each file: hundreds of them take twice as long to build, and make the archive that
//! the test jobs of CI download twice as large.

use proc_macro::TokenStream;
use std::path::Path;

#[path = "../../heki/tests/common/test_files.rs"]
mod test_files;

/// `test_files!()` in the root of a test target named `part...`: its share of the test files as
/// modules, and a test that fails when the share has changed since the build.
#[proc_macro]
pub fn test_files(_: TokenStream) -> TokenStream {
    let package = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let part = std::env::var("CARGO_CRATE_NAME").unwrap();
    let files = test_files::files_of(&part, Path::new(&package));
    let modules: String = (files.iter())
        .map(|file| format!("#[path = \"{file}.rs\"] mod {file};\n"))
        .collect();
    format!(
        r#"{modules}
        #[path = "common/paths.rs"] mod paths;
        #[path = "common/test_files.rs"] mod test_files;

        #[test]
        fn every_file_of_the_part_was_built_into_it() {{
            assert_eq!(
                test_files::files_of("{part}", &paths::manifest_dir()),
                {files:?},
                "a file came or went after the build: `touch crates/heki/tests/{part}.rs` and run the tests again"
            );
        }}"#
    )
    .parse()
    .unwrap()
}
