//! A `RUSTC_WORKSPACE_WRAPPER` for the test builds of CI. Cargo calls it as `wrapper RUSTC ARGS...`
//! for every crate of the workspace. It compiles test harnesses (the rustc calls that carry
//! `--test`) at `opt-level` 0 and passes every other call through unchanged, so the libraries and
//! the `heki` binary keep the level of the profile. The tests that run are the same ones. The
//! integration tests drive `heki` and compare its output, which gains nothing from optimization,
//! and the harness of a crate's unit tests compiles the whole crate a second time, for tests that
//! take under a minute of a shard even at 0.
//!
//! Build: `rustc -O scripts/ci_test_opt0.rs -o OUT` (about a second, the same on every platform).
use std::env;
use std::ffi::OsString;
use std::process::{exit, Command};

fn main() {
    let mut args = env::args_os().skip(1);
    let rustc = args
        .next()
        .expect("the wrapper is called with the path of rustc");
    let mut rest: Vec<OsString> = args.collect();
    if rest.iter().any(|arg| arg == "--test") {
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
