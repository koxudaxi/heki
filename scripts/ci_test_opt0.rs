//! A `RUSTC_WORKSPACE_WRAPPER` for the test builds of CI. Cargo calls it as `wrapper RUSTC ARGS...`
//! for every crate of the workspace. It compiles test harnesses (the rustc calls that carry
//! `--test`) at `opt-level` 0 and passes every other call through unchanged — via `SCCACHE_PATH`
//! when `SCCACHE_GHA_ENABLED` is `"true"` — so the libraries and the `heki` binary keep the level
//! of the profile and non-incremental builds cache the workspace libraries in sccache. The tests
//! that run are the same ones. The integration tests drive `heki` and compare its output, which
//! gains nothing from optimization, and the harness of a crate's unit tests compiles the whole
//! crate a second time, for tests that take under a minute of a shard even at 0.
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
    let is_test = rest.iter().any(|arg| arg == "--test");
    if is_test {
        for arg in &mut rest {
            let lowered = match arg.to_str() {
                Some(text) if text.starts_with("opt-level=") => "opt-level=0",
                Some(text) if text.starts_with("-Copt-level=") => "-Copt-level=0",
                _ => continue,
            };
            *arg = lowered.into();
        }
    }
    let sccache = (!is_test
        && env::var_os("SCCACHE_GHA_ENABLED").as_deref() == Some("true".as_ref()))
    .then(|| env::var_os("SCCACHE_PATH"))
    .flatten()
    .filter(|path| !path.is_empty());
    let mut command = match sccache {
        Some(wrapper) => {
            let mut cmd = Command::new(wrapper);
            cmd.arg(rustc);
            cmd
        }
        None => Command::new(rustc),
    };
    let status = command.args(rest).status().expect("rustc runs");
    exit(status.code().unwrap_or(1));
}
