//! `heki inspect SYMBOL --tests` (a preview): the tests pytest collects whose run reaches a
//! function, by node ID. A test reaches it when its own calls do, or the calls of a fixture
//! function pytest calls for it ([`FixtureCallers::tests`]). A call heki does not resolve
//! reaches nothing: the other tests whose run makes one are listed as open.

use crate::RunTexts;
use heki_diagnostics::Stylesheet;
use heki_effect::{FixtureCallers, FuncKey, ProjectIndex, TestBinding, TestRun};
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
    /// Whether heki reads which tests pytest collects: false when the project's pytest settings
    /// change it or load plugins, and then `tests` and `open` are empty.
    pub collection_known: bool,
    /// The tests, by node ID.
    pub tests: Vec<TestEntry>,
    /// The other tests whose run makes a call heki does not resolve, or whose class has a base
    /// outside the project that may give it fixtures, by node ID: they may reach the function
    /// too.
    pub open: Vec<String>,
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
    /// How the test file binds the function, or the outermost class of the node: `defined`,
    /// `import`, or `star-import`.
    pub bound: &'static str,
    /// The module it is imported from, or the module of the star import binding it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound_from: Option<String>,
    /// For `import`, the file of that module, relative to the project root.
    #[serde(skip)]
    bound_path: Option<String>,
    /// The class that defines the method, `module.qualname`, when the class of the node
    /// inherits it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherited_from: Option<String>,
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
    let node_id = |run: &TestRun| {
        let file = index.file_of(&FuncKey {
            module: run.test.module.clone(),
            qualname: "<module>".to_owned(),
        })?;
        Some(format!("{}::{}", rel_of(file), run.test.names.join("::")))
    };
    let entry = |run: &TestRun| {
        let node_id = node_id(run)?;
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
        let function = &run.test.function;
        let owner = function.qualname.rsplit_once('.').map(|(owner, _)| owner);
        let inherited = (run.test.class.as_ref())
            .zip(owner)
            .filter(|((module, class), owner)| {
                (module, class.as_str()) != (&function.module, *owner)
            })
            .map(|(_, owner)| format!("{}.{owner}", function.module));
        let (bound, bound_from) = match &run.test.bound {
            TestBinding::Defined => ("defined", None),
            TestBinding::Import(module) => ("import", Some(module.clone())),
            TestBinding::StarImport(module) => ("star-import", Some(module.clone())),
        };
        let bound_path = (bound == "import").then(|| {
            let body = FuncKey {
                module: bound_from.clone().unwrap_or_default(),
                qualname: "<module>".to_owned(),
            };
            index.file_of(&body).map_or_else(String::new, rel_of)
        });
        Some(TestEntry {
            node_id,
            function: function.fqn(),
            path,
            line,
            bound,
            bound_from,
            bound_path,
            inherited_from: inherited,
            fixture,
        })
    };
    let mut tests: Vec<TestEntry> = fixtures.tests().iter().filter_map(entry).collect();
    tests.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    tests.dedup_by(|a, b| a.node_id == b.node_id);
    let unresolved = index.reaching_unresolved();
    let open_run = |run: &&TestRun| {
        !run.test.requests_read()
            || unresolved.contains(&run.test.function)
            || run
                .fixtures
                .iter()
                .any(|c| unresolved.contains(&c.function))
    };
    let unlisted = |id: &String| tests.binary_search_by(|t| t.node_id.cmp(id)).is_err();
    let mut open: Vec<String> = (fixtures.tests().iter().filter(open_run))
        .filter_map(node_id)
        .filter(unlisted)
        .collect();
    open.sort();
    open.dedup();
    TestsReport {
        schema: TESTS_SCHEMA,
        function: key.fqn(),
        collection_known: fixtures.collection_known(),
        tests,
        open,
    }
}

/// The most open tests the text form names: `--output-format json` lists them all.
const MAX_OPEN_SHOWN: usize = 10;

/// The text form: a heading with the count, then one line per test, its node ID and, for a test
/// another file defines or whose fixture reaches the function, where.
pub fn render_tests_text(r: &TestsReport, s: &Stylesheet) -> String {
    let mut out = String::new();
    if !r.collection_known {
        let _ = writeln!(
            out,
            "{}  unknown: the project's pytest settings change what pytest collects or load plugins",
            s.heading("tests"),
        );
        return out;
    }
    let _ = writeln!(
        out,
        "{}  {}  {}",
        s.heading("tests"),
        r.tests.len(),
        s.dim(format_args!("(reaching {})", r.function))
    );
    for t in &r.tests {
        let mut notes = Vec::new();
        match (&t.bound_path, &t.bound_from) {
            (Some(path), _) => notes.push(format!("imported from {path}")),
            (None, Some(module)) => notes.push(format!("star import of {module}")),
            (None, None) => {}
        }
        if let Some(class) = &t.inherited_from {
            let name = class.rsplit('.').next().unwrap_or(class);
            notes.push(format!("inherited from {name}"));
        }
        if let Some(f) = &t.fixture {
            notes.push(format!(
                "fixture {}, {}",
                f.name,
                s.path_line(&f.path, f.line)
            ));
        }
        let notes: String = notes.iter().map(|n| format!("  ({n})")).collect();
        let _ = writeln!(out, "  {}{notes}", t.node_id);
    }
    if r.open.is_empty() {
        return out;
    }
    let _ = writeln!(
        out,
        "{}  {}  {}",
        s.heading("open"),
        r.open.len(),
        s.dim("(tests heki cannot follow: a call it does not resolve or a base class outside the project)")
    );
    for id in r.open.iter().take(MAX_OPEN_SHOWN) {
        let _ = writeln!(out, "  {id}");
    }
    if r.open.len() > MAX_OPEN_SHOWN {
        let more = r.open.len() - MAX_OPEN_SHOWN;
        let _ = writeln!(
            out,
            "  {}",
            s.dim(format_args!(
                "and {more} more (--output-format json lists them)"
            ))
        );
    }
    out
}
