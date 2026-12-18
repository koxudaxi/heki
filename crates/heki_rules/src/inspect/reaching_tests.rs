//! `heki inspect SYMBOL --tests` (a preview): the tests pytest collects whose run reaches a
//! function, by node ID. A test reaches it when its own calls do, or the calls of a fixture
//! function pytest calls for it ([`FixtureCallers::tests`]). A call heki does not resolve
//! reaches nothing.

use crate::RunTexts;
use heki_diagnostics::Stylesheet;
use heki_effect::{FixtureCallers, FuncKey, ProjectIndex, TestRun};
use serde::Serialize;
use std::fmt::Write;
use std::path::Path;

/// The format of the object, which it names: a preview until it is frozen as `tests-1`.
pub const TESTS_SCHEMA: &str = "tests-preview-1";

/// The tests that reach one function.
#[derive(Debug, Serialize)]
pub struct TestsReport {
    /// [`TESTS_SCHEMA`].
    pub schema: &'static str,
    /// The function, `module.qualname`.
    pub function: String,
    /// The tests, by node ID.
    pub tests: Vec<TestEntry>,
}

/// A test pytest collects that reaches the function.
#[derive(Debug, Serialize)]
pub struct TestEntry {
    /// pytest's node ID: the test file relative to the project root, then the classes of the
    /// test's node and its name.
    pub node_id: String,
    /// The function the test runs, `module.qualname`: the file's own, one it imports, or one
    /// its class inherits.
    pub function: String,
    /// Where the function is defined: the file, relative to the project root, and the line.
    pub path: String,
    pub line: u32,
    /// The fixture pytest calls for the test whose calls reach the function, when the test's own
    /// calls do not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixture: Option<FixtureEntry>,
}

/// A fixture function pytest calls for a test ([`TestEntry::fixture`]).
#[derive(Debug, Serialize)]
pub struct FixtureEntry {
    /// The name pytest registers it by.
    pub name: String,
    /// The function, `module.qualname`, and where it is defined.
    pub function: String,
    pub path: String,
    pub line: u32,
}

/// The tests of `fixtures` that reach `key`. `rel_of` gives a file of the project relative to
/// its root.
pub fn tests_report(
    index: &ProjectIndex,
    fixtures: &FixtureCallers<'_>,
    key: &FuncKey,
    rel_of: &dyn Fn(&Path) -> String,
    texts: &RunTexts<'_>,
) -> TestsReport {
    let reaching = index.reaching(key);
    let place = |function: &FuncKey, offset: u32| {
        let path = index.file_of(function)?;
        Some((rel_of(path), texts.line_col(path, offset).0))
    };
    let entry = |run: &TestRun| {
        let file = index.file_of(&FuncKey {
            module: run.test.module.clone(),
            qualname: "<module>".to_owned(),
        })?;
        let fixture = if reaching.contains(&run.test.function) {
            None
        } else {
            let called = (run.fixtures.iter()).find(|c| reaching.contains(&c.function))?;
            let (path, line) = place(&called.function, called.span.start)?;
            Some(FixtureEntry {
                name: called.name.clone(),
                function: called.function.fqn(),
                path,
                line,
            })
        };
        let (path, line) = place(&run.test.function, run.span.start)?;
        Some(TestEntry {
            node_id: format!("{}::{}", rel_of(file), run.test.names.join("::")),
            function: run.test.function.fqn(),
            path,
            line,
            fixture,
        })
    };
    let mut tests: Vec<TestEntry> = fixtures.tests().iter().filter_map(entry).collect();
    tests.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    tests.dedup_by(|a, b| a.node_id == b.node_id);
    TestsReport {
        schema: TESTS_SCHEMA,
        function: key.fqn(),
        tests,
    }
}

/// The text form: a heading with the count, then one line per test, its node ID and, for a test
/// another file defines or whose fixture reaches the function, where.
pub fn render_tests_text(r: &TestsReport, s: &Stylesheet) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}  {}  {}",
        s.heading("tests"),
        r.tests.len(),
        s.dim(format_args!("(reaching {})", r.function))
    );
    for t in &r.tests {
        let file = t.node_id.split("::").next().unwrap_or_default();
        let note = match &t.fixture {
            Some(f) => format!("  (fixture {}, {})", f.name, s.path_line(&f.path, f.line)),
            None if t.path != file => format!("  (defined at {})", s.path_line(&t.path, t.line)),
            None => String::new(),
        };
        let _ = writeln!(out, "  {}{note}", t.node_id);
    }
    out
}
