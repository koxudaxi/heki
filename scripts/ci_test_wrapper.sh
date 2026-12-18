# Sourced by the test-build steps of ci.yml (bash): compiles `scripts/ci_test_opt0.rs` and exports
# it as `RUSTC_WORKSPACE_WRAPPER`, so the test harnesses are built at `opt-level` 0 as the step's
# `CI_TEST_OPT0` says (`all` or `tests`). Exported here and not set in the step's environment:
# `rust-cache` hashes the `RUST*` variables of a job into its key.
ci_test_wrapper="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
ci_test_wrapper="${ci_test_wrapper//\\//}/ci_test_opt0"
if [ "${RUNNER_OS:-}" = Windows ]; then ci_test_wrapper="$ci_test_wrapper.exe"; fi
rustc -O scripts/ci_test_opt0.rs -o "$ci_test_wrapper"
export RUSTC_WORKSPACE_WRAPPER="$ci_test_wrapper"
unset ci_test_wrapper
