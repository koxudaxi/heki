//! The examples of the pages, run through the binary. The example of `README.md` and
//! `docs/index.md` reports what the image below it shows (`build_docs.py --check` compares the
//! image with the run), their contract reports what they say on the example project of
//! `docs/contracts/index.md`, the contract example of `docs/ownership.md` prints the output the
//! page shows, and the excerpts of the sample project in `tests/sample_service/` in
//! `docs/getting-started.md` are run on it. The runs on `docs/precision.md` and `docs/scope.md`
//! print what the pages show.

mod common;

use std::path::Path;

use common::{Project, repo_file, repo_root};

/// The part of `doc` from `start` to the first `end` after it, or to the end of `doc` when `end`
/// is `None`.
fn between<'a>(doc: &'a str, start: &str, end: Option<&str>) -> &'a str {
    let from = doc.find(start).unwrap_or_else(|| panic!("`{start}`"));
    let rest = &doc[from + start.len()..];
    let to = end.map_or(rest.len(), |end| {
        rest.find(end)
            .unwrap_or_else(|| panic!("`{end}` after `{start}`"))
    });
    &doc[from..from + start.len() + to]
}

/// The example of the landing pages: from its heading to the sentence after its files.
fn landing_example(doc: &str) -> &str {
    between(doc, "\n### Example\n", Some("\nBoth files pass Ruff"))
}

/// The contract example of `docs/ownership.md`.
fn ownership_example(doc: &str) -> &str {
    between(
        doc,
        "\n### Only the store changes the order\n",
        Some("\nThe files pass Ruff"),
    )
}

/// The fenced blocks of one example: `(language, text)`.
fn fenced(example: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = example;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        let (lang, body) = after.split_once('\n').unwrap();
        let close = body.find("\n```").unwrap();
        out.push((lang, &body[..=close]));
        rest = &body[close + 4..];
    }
    out
}

/// Writes the Python and TOML blocks of `example` to `p`, each at the path its first line names
/// (`# app/config.py`, `# heki.toml`), and returns the other blocks.
fn write_files<'a>(example: &'a str, p: &Project) -> Vec<(&'a str, &'a str)> {
    let mut others = Vec::new();
    let mut written = Vec::new();
    for (lang, text) in fenced(example) {
        match lang {
            "python" | "toml" => {
                let path = text.lines().next().unwrap().strip_prefix("# ").unwrap();
                assert!(!written.contains(&path), "the example writes {path} twice");
                p.write(path, text);
                written.push(path);
            }
            _ => others.push((lang, text)),
        }
    }
    assert!(!written.is_empty(), "{example}");
    others
}

#[test]
fn the_readme_example_reports_what_the_image_shows() {
    let readme = repo_file("README.md");
    let index = repo_file("docs/index.md");
    assert_eq!(
        landing_example(&readme),
        landing_example(&index),
        "README.md and docs/index.md show the same example"
    );
    let p = Project::new("readme_examples");
    let others = write_files(landing_example(&readme), &p);
    assert!(others.is_empty(), "{others:#?}");
    let (code, stdout, stderr) = p.heki(&["check"]);
    // An exact error, found with no configuration, fails the run.
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with("app/"))
        .collect();
    assert_eq!(reports.len(), 1, "{stdout}");
    assert!(
        reports[0].contains(": MUT114 (cached-result-mutation) [error] "),
        "{stdout}"
    );
}

#[test]
fn the_ownership_example_prints_what_the_page_shows() {
    let ownership = repo_file("docs/ownership.md");
    let example = ownership_example(&ownership);
    let p = Project::new("readme_ownership_example");
    let others = write_files(example, &p);
    let [("console", console)] = others[..] else {
        panic!("one console block: {others:#?}");
    };
    let (command, expected) = console.split_once('\n').unwrap();
    assert_eq!(command, "$ heki check");
    let (code, stdout, stderr) = p.heki(&["check"]);
    // The contract sets `fail = true`, so its report fails the run.
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_excerpt(expected, &format!("{stdout}{stderr}"), command);
}

/// The landing pages show the `call-owners` table of the example project of
/// `docs/contracts/index.md` as a `heki.toml` table, and say that `heki check` reports `save` in
/// `shop/web/views.py` with `MUT204` and fails.
#[test]
fn the_landing_contract_reports_what_the_pages_say() {
    let contracts = repo_file("docs/contracts/index.md");
    let project = between(
        &contracts,
        "\n## An example project\n",
        Some("\n### `write-owners`\n"),
    );
    let [("python", sources)] = fenced(project)[..] else {
        panic!("one Python block: {project}");
    };
    let section = between(&contracts, "\n### `call-owners`\n", Some("\n### "));
    let [("toml", table)] = fenced(section)[..] else {
        panic!("one TOML block: {section}");
    };
    let table = table.replace("[[tool.heki.", "[[");
    for page in ["README.md", "docs/index.md"] {
        let doc = repo_file(page);
        // The section ends at the next heading of its level.
        let walls = between(&doc, "\n## Walls from the code\n", Some("\n## "));
        assert_eq!(
            fenced(walls),
            [("toml", table.as_str())],
            "{page} shows the call-owners table of docs/contracts/index.md"
        );
        assert!(
            walls.contains("reports `MUT204` for the view `save` in `shop/web/views.py`"),
            "{page}: {walls}"
        );
    }
    let p = Project::new("readme_contract_example");
    // Each file of the block starts with a comment naming its path.
    for file in sources
        .split("\n\n\n# ")
        .map(|file| file.trim_start_matches("# "))
    {
        let (path, text) = file.split_once('\n').unwrap();
        p.write(path, text);
    }
    for package in ["shop", "shop/core", "shop/web"] {
        p.write(&format!("{package}/__init__.py"), "");
    }
    p.write("heki.toml", &table);
    let (code, stdout, stderr) = p.heki(&["check"]);
    // A report of a contract fails the run.
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with("shop/"))
        .collect();
    let [report] = reports[..] else {
        panic!("one report: {stdout}");
    };
    assert!(
        report.starts_with("shop/web/views.py:")
            && report.contains(": MUT204 (call-owner-violation) ")
            && report.contains("`save` calls `sqlite3.Connection.commit`"),
        "{stdout}"
    );
    assert!(
        stdout.contains("= help: Commit only through UnitOfWork.commit()."),
        "{stdout}"
    );
}

/// The `--diff` example of the `collections.deque` rewrite in docs/fixes.md: its console block,
/// from the command to the end of the output.
fn deque_example(doc: &str) -> &str {
    let start = doc
        .find("$ heki check --diff --extend-select OPT120,OPT121 jobs.py\n")
        .expect("the deque example");
    let end = doc[start..].find("\n```").expect("the end of its block");
    &doc[start..=start + end]
}

#[test]
fn the_deque_example_prints_what_the_pages_show() {
    let fixes = repo_file("docs/fixes.md");
    let (command, expected) = deque_example(&fixes).split_once('\n').unwrap();
    // The file before the rewrite: the diff's context and removed lines (a page may drop the
    // space of an empty context line).
    fn before(line: &str) -> Option<&str> {
        match line.chars().next() {
            None => Some(""),
            Some(' ' | '-') => Some(&line[1..]),
            Some(_) => None,
        }
    }
    let original: String = expected
        .lines()
        .skip_while(|l| !l.starts_with("@@ "))
        .skip(1)
        .take_while(|l| !l.starts_with("Would fix"))
        .filter_map(before)
        .map(|l| format!("{l}\n"))
        .collect();
    let p = Project::new("readme_deque_example");
    p.write("jobs.py", &original);
    let args: Vec<&str> = command
        .strip_prefix("$ heki ")
        .unwrap()
        .split_whitespace()
        .collect();
    let (code, stdout, stderr) = p.heki(&args);
    // A diff with something to apply exits with 1.
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(format!("{stdout}{stderr}"), expected);
}

/// The console block of a page that runs `heki recommend`, without the indentation of the list
/// item that may hold it.
fn sample_excerpt(doc: &str) -> String {
    let command = doc
        .lines()
        .position(|line| line.trim_start().starts_with("$ ") && line.ends_with(" recommend"))
        .expect("the recommend command of the excerpt");
    let lines: Vec<&str> = doc.lines().collect();
    let open = (0..command)
        .rev()
        .find(|&i| lines[i].trim_start() == "```console")
        .expect("the console block of the excerpt");
    let indent = &lines[open][..lines[open].len() - "```console".len()];
    lines[open + 1..]
        .iter()
        .take_while(|line| line.trim_start() != "```")
        .map(|line| format!("{}\n", line.strip_prefix(indent).unwrap_or(line)))
        .collect()
}

/// Every file below `from/rel`, written to `p` at its path below `from`.
fn copy_project(from: &Path, rel: &Path, p: &Project) {
    for entry in std::fs::read_dir(from.join(rel)).unwrap() {
        let name = rel.join(entry.unwrap().file_name());
        if from.join(&name).is_dir() {
            copy_project(from, &name, p);
        } else {
            let text = std::fs::read_to_string(from.join(&name)).unwrap();
            p.write(name.to_str().unwrap(), &text);
        }
    }
}

/// The lines of `expected` are an excerpt of `output`: the runs of lines between the `...` lines
/// are lines of `output` in a row, in the order they come.
fn assert_excerpt(expected: &str, output: &str, command: &str) {
    let lines: Vec<&str> = output.lines().collect();
    let expected: Vec<&str> = expected.lines().collect();
    let mut from = 0;
    for run in expected
        .split(|line| *line == "...")
        .filter(|run| !run.is_empty())
    {
        let at = (from..=lines.len().saturating_sub(run.len()))
            .find(|&i| lines[i..i + run.len()] == *run)
            .unwrap_or_else(|| {
                panic!("`{command}` does not print, after line {from}:\n{run:#?}\n{output}")
            });
        from = at + run.len();
    }
}

#[test]
fn the_sample_service_prints_the_excerpt_the_page_shows() {
    let p = Project::new("readme_sample_service");
    copy_project(&repo_root().join("tests/sample_service"), Path::new(""), &p);
    let excerpt = sample_excerpt(&repo_file("docs/getting-started.md"));
    // Each command, with the lines of the block up to the next one.
    let mut commands: Vec<(&str, String)> = Vec::new();
    for line in excerpt.lines() {
        match (line.strip_prefix("$ "), commands.last_mut()) {
            (Some(command), _) => commands.push((command, String::new())),
            (None, Some((_, expected))) => expected.push_str(&format!("{line}\n")),
            (None, None) => panic!("the excerpt starts with a command: {excerpt}"),
        }
    }
    assert_eq!(commands.len(), 2, "{excerpt}");
    for (command, expected) in &commands {
        // `uvx heki check` (a try without installing) and `heki check` run this build.
        let args: Vec<&str> = command
            .strip_prefix("uvx ")
            .unwrap_or(command)
            .strip_prefix("heki ")
            .unwrap_or_else(|| panic!("{command}"))
            .split_whitespace()
            .collect();
        let (code, stdout, stderr) = p.heki(&args);
        // Nothing fails the run on the sample: it is a project `heki check` passes.
        assert_eq!(code, 0, "{command}: {stderr}");
        assert_excerpt(expected, &format!("{stdout}{stderr}"), command);
    }
}

/// One command of a console block: its text without the `$ `, the output lines below it, and the
/// exit code a following `$ echo $?` shows.
struct ConsoleStep {
    command: String,
    expected: String,
    exit: Option<i32>,
}

/// The steps of a console block (`$ command`, its output, optionally `$ echo $?` and the code).
fn console_steps(block: &str) -> Vec<ConsoleStep> {
    let mut steps: Vec<ConsoleStep> = Vec::new();
    let mut lines = block.lines();
    while let Some(line) = lines.next() {
        match (line.strip_prefix("$ "), steps.last_mut()) {
            (Some("echo $?"), Some(step)) => {
                step.exit = Some(lines.next().expect("the exit code").parse().unwrap());
            }
            (Some(command), _) => steps.push(ConsoleStep {
                command: command.to_string(),
                expected: String::new(),
                exit: None,
            }),
            (None, Some(step)) => step.expected.push_str(&format!("{line}\n")),
            (None, None) => panic!("the block starts with a command: {block}"),
        }
    }
    steps
}

/// Runs every step of `block` on `p`: its output is what the page shows (an excerpt when the
/// page has `...` lines, the whole output otherwise), and its exit code is the one shown.
fn assert_console_runs(block: &str, p: &Project) {
    for step in console_steps(block) {
        let args: Vec<&str> = step
            .command
            .strip_prefix("heki ")
            .unwrap_or_else(|| panic!("{}", step.command))
            .split_whitespace()
            .collect();
        let (code, stdout, stderr) = p.heki(&args);
        let output = format!("{stdout}{stderr}");
        if step.expected.lines().any(|line| line == "...") {
            assert_excerpt(&step.expected, &output, &step.command);
        } else {
            assert_eq!(output, step.expected, "`{}`", step.command);
        }
        if let Some(exit) = step.exit {
            assert_eq!(code, exit, "`{}`: {output}", step.command);
        }
    }
}

/// The text of `doc` from `heading` to the next heading (`##` or deeper; a `# path` line inside a
/// Python block is not one), and its fenced blocks.
fn section_blocks<'a>(doc: &'a str, heading: &str) -> Vec<(&'a str, &'a str)> {
    let section = between(doc, heading, None);
    let end = section[heading.len()..]
        .find("\n##")
        .map(|i| i + heading.len());
    fenced(&section[..end.unwrap_or(section.len())])
}

/// The page shows `snippet` as a block: `text` contains it.
fn assert_shown(text: &str, snippet: &str) {
    assert!(text.contains(snippet), "{snippet}\nis not in\n{text}");
}

#[test]
fn the_precision_examples_print_what_the_page_shows() {
    let doc = repo_file("docs/precision.md");
    let blocks = section_blocks(&doc, "\n## At a glance\n");
    let python: Vec<&str> = blocks
        .iter()
        .filter(|(lang, _)| *lang == "python")
        .map(|(_, text)| *text)
        .collect();
    let console: Vec<&str> = blocks
        .iter()
        .filter(|(lang, _)| *lang == "console")
        .map(|(_, text)| *text)
        .collect();
    let [handler_a, fetch_b, handler_c] = python[..] else {
        panic!("three python blocks: {python:#?}");
    };
    let [run_a, run_b, run_c] = console[..] else {
        panic!("three console blocks: {console:#?}");
    };
    // The page shows the line that matters of each example; the files hold the rest.
    let fetch_a = "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n";
    let file_a = format!("{fetch_a}\n\n{handler_a}");
    let file_b = format!(
        "import requests\n\n\n{fetch_b}\n\nasync def handler(url, refresh):\n    return fetch(url, refresh)\n"
    );
    let file_c = handler_c.to_string();
    for (name, file, run) in [
        ("a", &file_a, run_a),
        ("b", &file_b, run_b),
        ("c", &file_c, run_c),
    ] {
        let p = Project::new(&format!("precision_example_{name}"));
        p.write("app.py", file);
        assert_console_runs(run, &p);
    }
    assert_shown(&file_a, handler_a);
    assert_shown(&file_b, fetch_b);
}

#[test]
fn the_scope_example_prints_what_the_page_shows() {
    let doc = repo_file("docs/scope.md");
    let blocks = section_blocks(
        &doc,
        "\n### Clean for Ruff, mypy, Pyright, Pyrefly, ty, and tach",
    );
    let [
        ("python", modules),
        ("python", models),
        ("toml", contract),
        ("console", run),
    ] = blocks[..]
    else {
        panic!("the blocks of the example: {blocks:#?}");
    };
    let p = Project::new("scope_example");
    // The first block holds three files, each starting with its `# path` line.
    for file in modules.split("\n\n\n# ") {
        let file = file.strip_prefix("# ").unwrap_or(file);
        let path = file.lines().next().unwrap();
        p.write(path, &format!("# {file}"));
    }
    p.write("app/models.py", models);
    p.write("pyproject.toml", contract);
    assert_console_runs(run, &p);
}
