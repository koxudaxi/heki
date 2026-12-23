//! The short page of every rule (`heki rule CODE`), run: heki reports the example the page shows,
//! with the severity the page states.

mod common;

use common::Project;
use rayon::prelude::*;
use serde_json::Value;

/// What an example leaves to its reader, by rule: text added to a file, before the example's own.
const SETUP: [(&str, &str, &str); 9] = [
    (
        "MUT204",
        "pkg/store.py",
        "class Reference: ...\n\n\nclass DataType:\n    def replace_reference(self, ref: Reference) -> None: ...\n\n\n\
         class FinalFacts: ...\n\n\n",
    ),
    (
        "MUT208",
        "a.py",
        "class DataType:\n    data_types: list[\"DataType\"]\n\n\nclass DataModel:\n    fields: list[object]\n\n\n\
         class GenerationStore:\n    def note_changed_models(self, *models: DataModel) -> None: ...\n\n    \
         def refresh_now(self) -> None: ...\n\n\n",
    ),
    (
        "MUT209",
        "pkg/generate.py",
        "def write_model(schema): ...\n\n\n",
    ),
    (
        "DATA103",
        "pyproject.toml",
        "[[tool.heki.ecosystem]]\nsymbol = \"a.Schema.default\"\ndata-value = \"json\"\n",
    ),
    (
        "DATA103",
        "a.py",
        "class Schema:\n    default: bool | int | str | None\n\n\n",
    ),
    (
        "EFF121",
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[project.scripts]\npkg = \"a:main\"\n",
    ),
    ("IMP107", "pyproject.toml", "[project]\nname = \"pkg\"\n"),
    (
        "IMP104",
        "tests/factories.py",
        "def make_order() -> object: ...\n",
    ),
    ("IMP202", "pkg/plugins/first.py", ""),
];

/// The fenced code blocks of `text`: the language and the lines of each.
fn blocks(text: &str) -> Vec<(&str, &str)> {
    let fenced = text.split("```").skip(1).step_by(2);
    fenced
        .map(|block| block.split_once('\n').unwrap())
        .collect()
}

/// The file a `# path.py` comment line names.
fn named_file(line: &str) -> Option<&str> {
    let path = line.strip_prefix("# ")?.split([' ', ',']).next()?;
    path.ends_with(".py").then_some(path)
}

/// The files a Python block holds, each below the comment naming it; `unnamed` without one.
fn files<'a>(block: &'a str, unnamed: &'a str) -> Vec<(&'a str, String)> {
    let mut files = vec![(unnamed, String::new())];
    for line in block.split_inclusive('\n') {
        if let Some(path) = named_file(line.trim_end()) {
            files.push((path, String::new()));
        }
        files.last_mut().unwrap().1.push_str(line);
    }
    files.retain(|(_, text)| !text.is_empty());
    files
}

/// Write the example of the rule `code` into a project as its page says: the configuration, the
/// files, and, before an edit it shows, the snapshot of the code before it. A later block that
/// names no file and is no edit is the repair.
fn project_of(code: &str, example: &str) -> Project {
    let p = Project::new(&format!("rule_example_{code}"));
    let added = |file: &str| -> String {
        let texts = SETUP.iter().filter(|s| (s.0, s.1) == (code, file));
        texts.map(|s| s.2).collect()
    };
    let lint = format!("[tool.heki.lint]\nextend-select = [\"{code}\"]\nheuristic = true\n\n");
    p.write(
        "pyproject.toml",
        &format!("{lint}{}", added("pyproject.toml")),
    );
    for (_, file, text) in SETUP
        .iter()
        .filter(|s| s.0 == code && s.1 != "pyproject.toml")
    {
        p.write(file, text);
    }
    let unnamed = if code == "IMP202" {
        "pkg/core/a.py"
    } else {
        "a.py"
    };
    let mut first = None;
    for (language, text) in blocks(example) {
        if language == "toml" {
            p.write(
                "pyproject.toml",
                &format!("{}\n{text}", p.read("pyproject.toml")),
            );
            continue;
        }
        let edit = example.contains("\nAfter an edit:\n");
        if first.is_some() && !edit && !text.starts_with("# ") {
            continue;
        }
        let edited = first.filter(|_| edit);
        if edited.is_some() {
            assert_eq!(p.heki(&["snapshot", "--write"]).0, 0, "{code}");
        }
        for (file, text) in files(text, edited.unwrap_or(unnamed)) {
            p.write(file, &format!("{}{text}", added(file)));
            first.get_or_insert(file);
        }
    }
    p
}

#[test]
fn heki_reports_the_example_of_every_short_page_with_the_severity_it_states() {
    let p = Project::new("rule_examples");
    let (_, rules, _) = p.heki(&["rule", "--all", "--output-format", "json"]);
    let rules: Vec<Value> = serde_json::from_str(&rules).unwrap();
    assert!(rules.len() > 60, "{}", rules.len());
    rules.par_iter().for_each(|rule| {
        let code = rule["code"].as_str().unwrap();
        let (_, page, _) = p.heki(&["rule", code]);
        let (_, example) = page.split_once("\nExample:\n").unwrap();
        let example = example.split("\nUse instead:\n").next().unwrap();
        let q = project_of(code, example);
        let (_, stdout, stderr) = q.check(&["--output-format", "json"]);
        let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let of_rule = || reports.iter().filter(|d| d["rule_code"] == code);
        // An exact rule can have a heuristic report beside its exact one.
        let report = (of_rule().find(|d| d["certainty"] == rule["certainty"]))
            .or_else(|| of_rule().next())
            .unwrap_or_else(|| panic!("{code}: no report of {example}\n{stderr}"));
        let text = q.read(report["path"].as_str().unwrap());
        let line = report["line"].as_u64().unwrap() as usize;
        let line = text.lines().nth(line - 1).unwrap();
        assert!(example.contains(line), "{code}: {line} is not in {example}");
        let severity = report["severity"].as_str().unwrap();
        assert!(
            page.contains(&format!(" Severity: {severity}.")),
            "{severity}: {page}"
        );
    });
}
