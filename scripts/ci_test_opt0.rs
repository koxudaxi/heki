//! A `RUSTC_WORKSPACE_WRAPPER` for the test builds of CI. Cargo calls it as `wrapper RUSTC ARGS...`
//! for every crate of the workspace. It compiles test harnesses (the rustc calls that carry
//! `--test`) at `opt-level` 0 and passes every other call through unchanged, so the libraries and
//! the `heki` binary keep the level of the profile. The tests that run are the same ones; only the
//! code of the harness crates, which drives `heki` and compares its output, is not optimized.
//!
//! `CI_TEST_OPT0=all`    every harness: integration tests and the unit tests of each crate
//! `CI_TEST_OPT0=tests`  integration tests only (the crate root is a `.rs` file under `tests`)
//! unset or any other value: no change.
//!
//! Build: `rustc -O scripts/ci_test_opt0.rs -o OUT` (about a second, the same on every platform).
use std::env;
use std::ffi::OsString;
use std::path::Path;
use std::process::{exit, Command};

fn main() {
    let mut args = env::args_os().skip(1);
    let rustc = args
        .next()
        .expect("the wrapper is called with the path of rustc");
    let mut rest: Vec<OsString> = args.collect();
    let mode = env::var("CI_TEST_OPT0").unwrap_or_default();
    let harness = rest.iter().any(|arg| arg == "--test");
    let integration = rest.iter().any(|arg| {
        let path = Path::new(arg);
        path.extension().is_some_and(|ext| ext == "rs")
            && path.components().any(|part| part.as_os_str() == "tests")
    });
    if harness && (mode == "all" || (mode == "tests" && integration)) {
        for arg in &mut rest {
            let lowered = match arg.to_str() {
                Some(text) if text.starts_with("opt-level=") => "opt-level=0",
                Some(text) if text.starts_with("-Copt-level=") => "-Copt-level=0",
                _ => continue,
            };
            *arg = lowered.into();
        }
    }
    let status = Command::new(rustc).args(rest).status().expect("rustc runs");
    exit(status.code().unwrap_or(1));
}
