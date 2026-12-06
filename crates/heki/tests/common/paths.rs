//! The workspace paths a test reads, taken when the test runs, so that the test binaries also run
//! from a copy of the workspace at another path: a nextest archive extracted with
//! `--workspace-remap` (docs/development.md, "Running the tests from an archive"). A path that
//! `env!` compiles into a test names the workspace the binary was built in, which the host that
//! runs the archive does not have. `architecture_walks.rs` fails on a test that compiles one in.
//!
//! The file uses only `std`: the unit tests of `heki_rules` and `heki_soundness` include it with
//! `#[path]`, and `common` (`common::heki_exe`) adds the `heki` binary.

#![allow(dead_code)]

use std::path::PathBuf;

/// The directory of the package whose test runs. Cargo and nextest set `CARGO_MANIFEST_DIR` when
/// they run a test (nextest to the remapped directory of an archive); a test binary started by
/// hand falls back to the directory it was built in.
pub fn manifest_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}

/// The top of the workspace: every package is `crates/<name>`.
pub fn repo_root() -> PathBuf {
    manifest_dir().join("../..")
}
