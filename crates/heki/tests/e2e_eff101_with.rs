//! `EFF101` follows the `__enter__` and `__exit__` a `with` statement runs, as it follows the
//! same methods called directly: the manager's blocking call is reported at the statement.

mod common;

use common::Project;
use serde_json::Value;

fn eff101(p: &Project) -> Vec<(u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const MANAGER: &str = r#"import time


class Scope:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        time.sleep(1)


class Quiet:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return None
"#;

#[test]
fn with_statement_reports_the_blocking_exit_as_the_direct_call_does() {
    let p = Project::new("eff101_with");
    let source = format!(
        r#"{MANAGER}

async def direct():
    scope = Scope()
    scope.__exit__(None, None, None)


async def via_with():
    with Scope():
        pass


async def quiet():
    with Quiet():
        pass


def sync_with():
    with Scope():
        pass
"#
    );
    p.write("m.py", &source);
    let found = eff101(&p);
    let lines: Vec<u64> = found.iter().map(|(line, _)| *line).collect();
    let at = |needle: &str| (source.lines().position(|l| l.contains(needle)).unwrap() + 1) as u64;
    assert_eq!(
        lines,
        vec![at("scope.__exit__"), at("with Scope():")],
        "{found:?}"
    );
    assert_eq!(found[0].1, "direct");
    assert_eq!(found[1].1, "via_with");
}

#[test]
fn with_statement_reports_a_blocking_file_call_under_eff105_alone() {
    let p = Project::new("eff105_with");
    p.write(
        "m.py",
        r#"class Files:
    def __enter__(self):
        open("x").read()
        return self

    def __exit__(self, *exc):
        return None


async def via_with():
    with Files():
        pass
"#,
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF105"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<_> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(found, ["via_with"], "{stdout}");
}
