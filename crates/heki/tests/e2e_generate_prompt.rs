//! `heki check --generate-prompt` end to end: the Markdown prompt and its JSON object, which
//! hold the configuration, the rules that apply, the diagnostics of the run, the question, and
//! how to answer; the JSON Schema of the object; the cap on the diagnostics; and a run that
//! writes nothing.

mod common;

use common::{Project, schema};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const API: &str = "import time


def load():
    time.sleep(1)


async def handler():
    load()


def build(xs):
    out = []
    for x in xs:
        out = out + [x]
    return out
";

const STORE: &str = "class Store:
    def __init__(self):
        self.items = []


def add(store: Store):
    store.items.append(1)
";

/// A loop that makes a request only when `flag` is set: a heuristic report of the exact rule
/// `EFF102`, which a run that does not name the rule withholds.
const MAYBE_REQUEST_PER_ITEM: &str = "import requests


def fetch_all(urls, flag):
    for u in urls:
        if flag:
            requests.get(u, timeout=5)
";

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki]
src = ["src"]

[tool.heki.lint]
extend-select = ["EFF105", "OPT101"]
ignore = ["OPT110"]
fail-on = "warning"

[tool.heki.lint.per-file-ignores]
"tests/*" = ["EFF101"]

[[tool.heki.write-owners]]
name = "store"
targets = ["app.store.Store.items"]
allowed-writers = ["Store.*"]
message = "use Store.add()"

[[tool.heki.readonly-returns]]
name = "shared"
producers = ["app.store.shared"]
"#;

/// A project with a source root, a selection, two contracts, and two diagnostics in `app/api.py`.
fn configured(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", CONFIG)
        .write("src/app/__init__.py", "")
        .write("src/app/api.py", API)
        .write("src/app/store.py", STORE);
    p
}

/// `heki check <args> --generate-prompt [question]`, which must exit with 0: stdout.
fn prompt(p: &Project, args: &[&str]) -> String {
    let all = [&["check"][..], args].concat();
    let (code, out, err) = p.heki(&all);
    assert_eq!(code, 0, "{out}\n{err}");
    out
}

/// The JSON object of the prompt, validated against the schema the binary prints.
fn prompt_json(p: &Project, args: &[&str]) -> Value {
    let all = [args, &["--output-format", "json"]].concat();
    let out = prompt(p, &all);
    let object: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let errors = schema::errors(&schema(p), &object);
    assert!(errors.is_empty(), "{errors:#?}\n{object:#}");
    object
}

fn schema(p: &Project) -> Value {
    let (code, out, err) = p.heki(&["check", "--output-format-json-schema", "generate-prompt"]);
    assert_eq!((code, err.as_str()), (0, ""));
    serde_json::from_str(&out).unwrap()
}

/// The `concise` lines of `heki check <args>`, as the user runs it.
fn concise(p: &Project, args: &[&str]) -> Vec<String> {
    let all = [&["check", "--output-format", "concise"][..], args].concat();
    let (_, out, _) = p.heki(&all);
    // The reports only, in the order of the report (the prompt and the JSON keep it): the text
    // output lists the possible bugs and the improvements under headings after the bugs.
    let mut lines: Vec<String> = (out.lines())
        .filter(|l| {
            !l.is_empty() && !l.starts_with("Improvements: ") && !l.starts_with("Possible bugs: ")
        })
        .map(str::to_owned)
        .collect();
    lines.sort_by_key(|l| {
        let mut parts = l.split(':');
        (
            parts.next().unwrap().to_owned(),
            parts.next().unwrap().parse::<u32>().unwrap(),
        )
    });
    lines
}

/// The section of the Markdown prompt under `## heading`, up to the next `## `.
fn section<'t>(text: &'t str, heading: &str) -> &'t str {
    let start = text
        .find(&format!("\n## {heading}\n\n"))
        .unwrap_or_else(|| panic!("no `## {heading}`: {text}"));
    let body = &text[start + heading.len() + 6..];
    body.find("\n## ").map_or(body, |end| &body[..end])
}

/// Every rule of `heki rule --all --output-format json`, by code.
fn rule_records(p: &Project) -> Vec<Value> {
    let (code, out, _) = p.heki(&["rule", "--all", "--output-format", "json"]);
    assert_eq!(code, 0);
    serde_json::from_str(&out).unwrap()
}

/// The first paragraph of a rule's "What a report states", on one line.
fn first_claim_paragraph(doc: &str) -> String {
    let (_, rest) = doc.split_once("\n## What a report states\n").unwrap();
    let paragraph = rest.trim_start().split("\n\n").next().unwrap();
    paragraph.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_prompt_holds_the_configuration_rules_diagnostics_question_and_guidance() {
    let p = configured("prompt_text");
    let text = prompt(
        &p,
        &[
            "--generate-prompt",
            "Why is handler reported, and where does the fix go?",
        ],
    );
    assert!(
        text.starts_with("# Consulting a model about heki\n\n"),
        "{text}"
    );
    assert_eq!(
        section(&text, "Question"),
        "Why is handler reported, and where does the fix go?\n"
    );
    assert_eq!(
        section(&text, "Configuration"),
        r#"- Project root: `.`
- Configuration file: `pyproject.toml`
- Target Python version: `py312`
- Source roots: `src` (the `src` setting)
- `select`: the default rules
- `extend-select`: `EFF105`, `OPT101`
- `ignore`: `OPT110`
- `per-file-ignores`: `tests/*`: `EFF101`
- `lint.heuristic`: `false`
- `fail-on`: `warning`
- Baseline: none

### Contracts

```toml
[[tool.heki.readonly-returns]]
name = "shared"
deep = false
producers = ["app.store.shared"]

[[tool.heki.write-owners]]
name = "store"
allowed-writers = ["Store.*"]
message = "use Store.add()"
targets = ["app.store.Store.items"]
```
"#
    );

    // Each rule that applies, with what `heki rule` says of it.
    let rules = section(&text, "Rules that apply");
    assert!(
        rules.contains("`heki rule <CODE> --full` prints"),
        "{rules}"
    );
    for r in rule_records(&p) {
        let code = r["code"].as_str().unwrap();
        let line = format!(
            "- `{code}` (`{}`, {}, {}): {}\n",
            r["slug"].as_str().unwrap(),
            r["certainty"].as_str().unwrap(),
            r["activation"].as_str().unwrap(),
            first_claim_paragraph(r["doc"].as_str().unwrap())
        );
        // `ignore` removes `OPT110`, and `EFF105` is opt-in and selected.
        let applies = match code {
            "OPT110" => false,
            "EFF105" | "OPT101" => true,
            _ => r["default_enabled"] == true,
        };
        assert_eq!(rules.contains(&line), applies, "{code}: {rules}");
    }
    // No rule is off for being heuristic.
    assert!(!rules.contains("are off"), "{rules}");

    // The diagnostics as `heki check --output-format concise` prints them: `EFF101` and
    // `OPT101` in `app/api.py`, and the contract's `MUT201` in `app/store.py`.
    let lines = concise(&p, &[]);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(
        section(&text, "Diagnostics"),
        format!(
            "`heki check` reported 3 diagnostic(s) in 3 file(s):\n\n```text\n{}\n```\n",
            lines.join("\n")
        )
    );
    let guidance = section(&text, "How to answer");
    for words in [
        "at its root cause",
        "Do not silence a diagnostic",
        "A `heuristic` diagnostic can be wrong about the code",
        "Rely on proven fixes only",
        "Never make a run pass by weakening or widening a contract",
        "`allowed-writers`, `allowed-readers`, `allowed-callers`, `allowed`, `forbid`",
        "adding a suppression, or by growing a baseline",
        "write a contract",
        "https://heki.koxudaxi.dev/configuration/#contracts",
        "write the thin wall the maintainers intend in `heki.toml`",
        "with a `message` on each table that says what to do instead",
        "Do not copy the coupling the code has today into an allowed list",
        "`heki check --baseline <file> --update-baseline`",
    ] {
        assert!(guidance.contains(words), "{words}: {guidance}");
    }

    // Any format but JSON prints the Markdown prompt; the paths come before the question.
    let concise_format = prompt(
        &p,
        &[
            "src",
            "--output-format",
            "concise",
            "--generate-prompt",
            "Why is handler reported, and where does the fix go?",
        ],
    );
    assert_eq!(concise_format, text);
}

/// The command line chooses the rules with `--select` / `--extend-select`: the guidance names the
/// fix command with that selection, because `--fix` rewrites only the rules the run selects. A
/// run whose selection comes from the configuration keeps the plain command.
#[test]
fn the_guidance_of_a_cli_selection_names_the_fix_command_with_it() {
    let p = configured("prompt_cli_selection");
    let text = prompt(&p, &["--generate-prompt", "--extend-select", "EFF102"]);
    let guidance = section(&text, "How to answer");
    assert!(
        guidance.contains(
            "Rely on proven fixes only: `heki check --fix --extend-select EFF102` applies the \
             rewrites heki proved safe for the rules this run selects, and the `blocker` of a \
             diagnostic names what keeps its rewrite from being safe. `--fix` rewrites only the \
             rules the run selects: give it the selection of this run."
        ),
        "{guidance}"
    );
    let object = prompt_json(&p, &["--generate-prompt", "--extend-select", "EFF102"]);
    let items: Vec<String> = object["guidance"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| format!("- {}", g.as_str().unwrap()))
        .collect();
    assert_eq!(guidance.trim_end(), items.join("\n"));

    let selected = prompt(
        &p,
        &[
            "--generate-prompt",
            "--select",
            "OPT101,EFF101",
            "--ignore",
            "OPT110",
        ],
    );
    let guidance = section(&selected, "How to answer");
    assert!(
        guidance.contains("`heki check --fix --select OPT101,EFF101 --ignore OPT110`"),
        "{guidance}"
    );

    // A selector list with spaces inside an entry joins to one argument the shell keeps whole.
    let spaced = prompt(&p, &["--generate-prompt", "--select", "OPT101, EFF101"]);
    let spaced_guidance = section(&spaced, "How to answer");
    assert!(
        spaced_guidance.contains("`heki check --fix --select OPT101,EFF101`"),
        "{spaced_guidance}"
    );

    let ignored = prompt(&p, &["--generate-prompt", "--ignore", "OPT101"]);
    let ignored_guidance = section(&ignored, "How to answer");
    assert!(
        ignored_guidance.contains("`heki check --fix --ignore OPT101`"),
        "{ignored_guidance}"
    );

    let plain = prompt(&p, &["--generate-prompt"]);
    let plain_guidance = section(&plain, "How to answer");
    assert!(
        plain_guidance.contains(
            "Rely on proven fixes only: `heki check --fix` applies the \
             rewrites heki proved safe"
        ),
        "{plain_guidance}"
    );
    assert!(!plain_guidance.contains("--fix --"), "{plain_guidance}");
}

#[test]
fn the_json_object_holds_the_same_content_and_follows_its_schema() {
    let p = configured("prompt_json");
    let question = "Why is handler reported?";
    let object = prompt_json(&p, &["--generate-prompt", question]);
    let text = prompt(&p, &["--generate-prompt", question]);
    assert_eq!(object["version"], 4);
    assert_eq!(object["question"], question);
    assert_eq!(
        object["configuration"],
        json!({
            "root": ".",
            "config_file": "pyproject.toml",
            "target_version": "py312",
            "source_roots": ["src"],
            "source_roots_from": "src",
            "selection": {
                "select": null,
                "extend_select": ["EFF105", "OPT101"],
                "ignore": ["OPT110"],
                "per_file_ignores": {"tests/*": ["EFF101"]},
                "heuristic": false,
                "fail_on": "warning",
            },
            "baseline": null,
            "contracts": {
                "call-owners": [],
                "effect-boundaries": [],
                "import-boundaries": [],
                "invalidation": [],
                "read-owners": [],
                "readonly-returns": [
                    {"name": "shared", "producers": ["app.store.shared"], "deep": false},
                ],
                "walk-mirrors": [],
                "write-owners": [{
                    "name": "store",
                    "targets": ["app.store.Store.items"],
                    "allowed-writers": ["Store.*"],
                    "message": "use Store.add()",
                }],
            },
        })
    );
    // Run from below the project root, the root is a path outside the working directory, which
    // `heki check` prints as it is.
    let out = common::heki_command()
        .args(["check", "--generate-prompt", "--output-format", "json"])
        .current_dir(p.dir.join("src"))
        .output()
        .unwrap();
    let below: Value = serde_json::from_slice(&out.stdout).unwrap();
    let root = below["configuration"]["root"].as_str().unwrap();
    let name = p.dir.file_name().unwrap().to_str().unwrap();
    assert!(root.ends_with(name) && root != name, "{root}");
    // The rules of the text, in its order, with the same facts.
    let rules = section(&text, "Rules that apply");
    let listed: Vec<String> = object["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            format!(
                "- `{}` (`{}`, {}, {}): {}",
                r["code"].as_str().unwrap(),
                r["slug"].as_str().unwrap(),
                r["certainty"].as_str().unwrap(),
                r["activation"].as_str().unwrap(),
                r["claim"].as_str().unwrap()
            )
        })
        .collect();
    let text_rules: Vec<&str> = rules.lines().filter(|l| l.starts_with("- `")).collect();
    assert_eq!(listed, text_rules);
    assert!(object.get("heuristic_rules_off").is_none());
    let lines = concise(&p, &[]);
    let diagnostics = &object["diagnostics"];
    let shown: Vec<String> = diagnostics["shown"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let label = if d["certainty"] == "heuristic" {
                " [heuristic]"
            } else {
                ""
            };
            format!(
                "{}:{}:{}: {}{label} {}",
                d["path"].as_str().unwrap(),
                d["line"],
                d["column"],
                d["rule_code"].as_str().unwrap(),
                d["message"].as_str().unwrap()
            )
        })
        .collect();
    // The JSON object has no severity, so the severity is left out of the concise lines.
    let without_severity: Vec<String> = lines
        .iter()
        .map(|line| {
            line.replace(" [error]", "")
                .replace(" [warning]", "")
                .replace(" [warning, heuristic]", " [heuristic]")
                .replace(" [error, heuristic]", " [heuristic]")
        })
        .collect();
    assert_eq!(shown, without_severity);
    assert_eq!(
        (
            &diagnostics["files_checked"],
            &diagnostics["total"],
            &diagnostics["omitted"],
            &diagnostics["limit_bytes"],
            &diagnostics["heuristic_reports_withheld"],
            &diagnostics["files_not_analyzed"],
        ),
        (
            &json!(3),
            &json!(3),
            &json!(0),
            &json!(16384),
            &json!(0),
            &json!([])
        )
    );
    let guidance = section(&text, "How to answer");
    let items: Vec<String> = object["guidance"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| format!("- {}", g.as_str().unwrap()))
        .collect();
    assert_eq!(guidance.trim_end(), items.join("\n"));

    // The schema check fails an object the schema does not describe.
    let schema = schema(&p);
    let mut broken = object.clone();
    broken["diagnostics"]["shown"][0]["line"] = json!("9");
    broken["rules"][0]["activation"] = json!("sometimes");
    broken["configuration"]["extra"] = json!(true);
    broken.as_object_mut().unwrap().remove("guidance");
    assert_eq!(
        schema::errors(&schema, &broken),
        [
            "/: no `guidance`",
            "/configuration: `extra` is not allowed",
            "/diagnostics/shown/0/line: \"9\" is not of type integer",
            "/rules/0/activation: \"sometimes\" is not one of [\"default\",\"opt-in\",\"contract\"]",
        ]
    );
}

#[test]
fn detected_workspace_member_packages_are_listed() {
    let p = Project::new("prompt_workspace");
    p.write(
        "pyproject.toml",
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
    )
    .write("packages/core/pyproject.toml", "")
    .write("packages/core/src/acme_core/io.py", "x = 1\n")
    .write("packages/api/pyproject.toml", "")
    .write("packages/api/acme_api/__init__.py", "");
    let text = prompt(&p, &["--generate-prompt"]);
    assert!(
        section(&text, "Configuration").contains(
            "- Source roots: `packages/core/src` (detected)\n- Workspace member packages, each \
             named below its member: `packages/api/acme_api`\n"
        ),
        "{text}"
    );
    let object = prompt_json(&p, &["--generate-prompt"]);
    assert_eq!(
        object["configuration"]["member_packages"],
        json!(["packages/api/acme_api"])
    );
    // Without workspace members the key is absent.
    p.write("pyproject.toml", "");
    let object = prompt_json(&p, &["--generate-prompt"]);
    assert_eq!(object["configuration"].get("member_packages"), None);
}

#[test]
fn a_run_without_a_question_contracts_configuration_or_diagnostics_says_so() {
    let p = Project::new("prompt_bare");
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    p.write("src/pkg/__init__.py", "")
        .write("src/pkg/ok.py", "def f(x):\n    return x\n");
    let text = prompt(&p, &["--generate-prompt", "--heuristic"]);
    assert_eq!(
        section(&text, "Question"),
        "No question was given: explain what the diagnostics below mean and how to fix each one \
         at its root.\n"
    );
    let configuration = section(&text, "Configuration");
    for line in [
        "- Configuration file: none (the defaults)\n",
        "- Source roots: `src` (detected)\n",
        "- `lint.heuristic`: `true`\n",
        "- `fail-on`: `error`\n",
        "\n### Contracts\n\nNo contract is declared.\n",
    ] {
        assert!(configuration.contains(line), "{line}: {configuration}");
    }
    // With `--heuristic`, no rule is off either.
    assert!(
        !section(&text, "Rules that apply").contains("are off"),
        "{text}"
    );
    assert_eq!(
        section(&text, "Diagnostics"),
        "`heki check` reported no diagnostic in 2 file(s).\n"
    );
    let object = prompt_json(&p, &["--generate-prompt", ""]);
    assert_eq!(object["question"], Value::Null);
    assert_eq!(object["configuration"]["config_file"], Value::Null);
    assert_eq!(object["configuration"]["source_roots_from"], "detected");

    // A project whose modules are named from its root.
    let p = Project::new("prompt_flat");
    p.write("app.py", "def f(x):\n    return x\n");
    let text = prompt(
        &p,
        &["--generate-prompt", "--select", "EFF101,OPT101,EFF105"],
    );
    assert!(
        text.contains(
            "- Source roots: none: module names start at the project root\n- `select`: \
             `EFF101`, `OPT101`, `EFF105`\n"
        ),
        "{text}"
    );
    let object = prompt_json(
        &p,
        &["--generate-prompt", "--select", "EFF101,OPT101,EFF105"],
    );
    let codes: Vec<&str> = object["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["code"].as_str().unwrap())
        .collect();
    // The rules of contracts run whatever the selection lists.
    let contracts =
        |code: &&str| code.starts_with("MUT20") || ["EFF201", "IMP201", "IMP202"].contains(code);
    let (of_contracts, selected): (Vec<&str>, Vec<&str>) = codes.into_iter().partition(contracts);
    assert_eq!(selected, ["EFF101", "EFF105", "OPT101"]);
    assert_eq!(of_contracts.len(), 12);
}

#[test]
fn the_diagnostics_are_capped_with_a_note_counting_the_rest() {
    let p = Project::new("prompt_cap");
    let functions: String = (0..400)
        .map(|i| {
            format!(
                "def build_{i}(xs):\n    out = []\n    for x in xs:\n        out = out + [x]\n    return out\n\n\n"
            )
        })
        .collect();
    p.write("app.py", &functions);
    let selected = ["--extend-select", "OPT101"];
    let lines = concise(&p, &selected);
    assert_eq!(lines.len(), 400);
    let object = prompt_json(&p, &[&selected[..], &["--generate-prompt"]].concat());
    let diagnostics = &object["diagnostics"];
    let shown = diagnostics["shown"].as_array().unwrap().len();
    let omitted = diagnostics["omitted"].as_u64().unwrap() as usize;
    assert_eq!(
        (diagnostics["total"].as_u64(), shown + omitted),
        (Some(400), 400)
    );
    // Every line that fits, and not one more.
    let bytes = |n: usize| lines[..n].iter().map(|l| l.len() + 1).sum::<usize>();
    assert!(bytes(shown) <= 16384 && bytes(shown + 1) > 16384, "{shown}");

    let text = prompt(&p, &[&selected[..], &["--generate-prompt"]].concat());
    let section = section(&text, "Diagnostics");
    assert_eq!(
        section,
        format!(
            "`heki check` reported 400 diagnostic(s) in 1 file(s):\n\n```text\n{}\n```\n\n{omitted} \
             more diagnostic(s) are not shown: the prompt holds 16384 bytes of them. `heki check \
             --output-format concise` lists every one.\n",
            lines[..shown].join("\n")
        )
    );
}

#[test]
fn a_baseline_withheld_heuristic_reports_and_files_heki_cannot_parse_are_said() {
    let p = Project::new("prompt_baseline");
    p.write("app.py", API);
    let baseline = ["--baseline", "b.toml"];
    let (code, _, err) = p.heki(&[&["check"][..], &baseline, &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{err}");
    p.write("more.py", API)
        .write("fetch.py", MAYBE_REQUEST_PER_ITEM)
        .write("broken.py", "def f(:\n");
    let text = prompt(&p, &[&baseline[..], &["--generate-prompt"]].concat());
    let configuration = section(&text, "Configuration");
    assert!(
        configuration
            .contains("- Baseline: `b.toml` (only the reports it does not allow are shown)\n"),
        "{configuration}"
    );
    let regressions = concise(&p, &baseline);
    assert!(
        regressions.len() == 3
            && regressions[0].starts_with("broken.py:1:7: invalid-syntax ")
            && regressions[1..].iter().all(|l| l.starts_with("more.py:")),
        "{regressions:?}"
    );
    let diagnostics = section(&text, "Diagnostics");
    assert!(
        diagnostics.starts_with(&format!(
            "`heki check` reported 3 diagnostic(s) in 4 file(s), among the reports the baseline \
             does not allow:\n\n```text\n{}\n```\n",
            regressions.join("\n")
        )),
        "{diagnostics}"
    );
    // The prompt counts the heuristic report the run withholds, as the JSON object below does,
    // unless the command line leaves such reports out.
    let note = "\nNot shown: 1 heuristic report(s), which may be wrong about the code (`--heuristic` lists them).\n";
    let selects = [&baseline[..], &["--extend-select", "OPT103"]].concat();
    let left_out = [&baseline[..], &["--no-heuristic"]].concat();
    for (args, told) in [
        (&baseline[..], true),
        (&[], true),
        (&selects, true),
        (&left_out, false),
    ] {
        let text = prompt(&p, &[args, &["--generate-prompt"]].concat());
        let diagnostics = section(&text, "Diagnostics");
        assert_eq!(diagnostics.contains(note), told, "{args:?}: {diagnostics}");
    }
    assert!(
        diagnostics.ends_with(
            "\nheki could not analyze these files, so nothing they do is known:\n\n- broken.py:1:7: \
             syntax error: Expected a parameter or the end of the parameter list (2 error(s))\n"
        ),
        "{diagnostics}"
    );
    let object = prompt_json(&p, &[&baseline[..], &["--generate-prompt"]].concat());
    assert_eq!(object["configuration"]["baseline"], "b.toml");
    assert_eq!(object["diagnostics"]["heuristic_reports_withheld"], 1);
    let not_analyzed = object["diagnostics"]["files_not_analyzed"]
        .as_array()
        .unwrap();
    assert!(
        not_analyzed.len() == 1
            && not_analyzed[0]
                .as_str()
                .unwrap()
                .starts_with("broken.py:1:"),
        "{not_analyzed:?}"
    );
}

/// `MUT103` applies where the run compares the effects a snapshot recorded, in both formats.
#[test]
fn a_rule_without_the_snapshot_it_compares_with_does_not_apply() {
    let p = Project::new("prompt_snapshot_rules");
    p.write("api.py", "def add(items, x):\n    return items + [x]\n");
    let saved = ".heki-summary-snapshot.json";
    p.write("heki.toml", "[lint]\nselect = [\"MUT103\"]\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let effects = p.read(saved);
    let mut api: Value = serde_json::from_str(&effects).unwrap();
    api.as_object_mut().unwrap().remove("functions").unwrap();
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    std::fs::remove_file(p.dir.join(saved)).unwrap();
    for (snapshot, applies) in [
        (None, false),
        (Some(api.to_string()), false),
        (Some(effects), true),
    ] {
        if let Some(text) = &snapshot {
            p.write(saved, text);
        }
        for select in ["ALL", "MUT", "MUT103,MUT107"] {
            let args = ["--select", select, "--generate-prompt"];
            let rules = &prompt_json(&p, &args)["rules"];
            let codes: Vec<&str> = (rules.as_array().unwrap().iter())
                .map(|r| r["code"].as_str().unwrap())
                .collect();
            assert_eq!(codes.contains(&"MUT103"), applies, "{select}: {codes:?}");
            assert!(codes.contains(&"MUT107"), "{select}: {codes:?}");
            let text = prompt(&p, &args);
            let listed = section(&text, "Rules that apply");
            assert_eq!(listed.contains("MUT103"), applies, "{select}: {listed}");
            let count = format!("runs these {} rule(s)", codes.len());
            assert!(listed.contains(&count), "{select}: {listed}");
        }
    }
}

/// The count of withheld reports has those of the heuristic rules `ALL` runs in it, without
/// those a baseline allows: version 4 of the object.
#[test]
fn the_count_of_withheld_reports_has_every_running_rule_and_no_allowed_report() {
    let p = Project::new("prompt_withheld_count");
    let key = "class Key:\n    def __init__(self, name):\n        self.name = name\n\n    def __hash__(self):\n        return hash(self.name)\n\n    def rename(self, name):\n        self.name = name\n";
    p.write("key.py", key);
    let record = [
        "check",
        "--select",
        "ALL",
        "--heuristic",
        "--baseline",
        "b.toml",
    ];
    let (code, _, err) = p.heki(&[&record[..], &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{err}");
    p.write("other.py", key);
    for (args, withheld) in [
        (&[][..], 0),
        (&["--select", "ALL"], 2),
        (&["--select", "ALL", "--baseline", "b.toml"], 1),
        (&["--select", "ALL", "--touched", "key.py"], 1),
        (&["--select", "ALL", "--heuristic"], 0),
    ] {
        let object = prompt_json(&p, &[args, &["--generate-prompt"]].concat());
        assert_eq!(object["version"], 4);
        let found = &object["diagnostics"]["heuristic_reports_withheld"];
        assert_eq!(found, withheld, "{args:?}");
    }
}

#[test]
fn a_touched_run_holds_the_reports_that_touch_the_files() {
    let p = Project::new("prompt_touched");
    p.write("app/__init__.py", "")
        .write(
            "app/slow.py",
            "import time\n\n\ndef load():\n    time.sleep(1)\n",
        )
        .write(
            "app/api.py",
            "from app.slow import load\n\n\nasync def handler():\n    load()\n",
        )
        .write(
            "app/jobs.py",
            "import time\n\n\nasync def tick():\n    time.sleep(1)\n",
        );
    let args = ["--touched", "app/slow.py", "gone.py", "--generate-prompt"];
    let (code, text, err) = p.heki(&[&["check"][..], &args[..]].concat());
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        err.matches("warning: `--touched` names 1 path(s)").count(),
        1,
        "{err}"
    );
    let configuration = section(&text, "Configuration");
    assert!(
        configuration.contains(
            "- Touched files: `app/slow.py` (only the reports in one of them, or with a hop of their call chain in one, are shown)\n"
        ),
        "{configuration}"
    );
    let shown = concise(&p, &["--touched", "app/slow.py"]);
    assert!(
        shown.len() == 1 && shown[0].starts_with("app/api.py:5:5: EFF101 "),
        "{shown:?}"
    );
    let diagnostics = section(&text, "Diagnostics");
    assert!(
        diagnostics.starts_with(&format!(
            "`heki check` reported 1 diagnostic(s) in 4 file(s), among the reports that touch \
             the touched files:\n\n```text\n{}\n```\n",
            shown[0]
        )),
        "{diagnostics}"
    );
    let object = prompt_json(&p, &args);
    assert_eq!(object["configuration"]["touched"], json!(["app/slow.py"]));
    assert_eq!(object["diagnostics"]["total"], 1);
    assert_eq!(object["diagnostics"]["shown"][0]["path"], "app/api.py");
    let whole = prompt_json(&p, &["--generate-prompt"]);
    assert!(whole["configuration"].get("touched").is_none(), "{whole:#}");
    assert_eq!(whole["diagnostics"]["total"], 2);
    // With a baseline, the reports it does not allow among those that touch the files.
    let (code, _, err) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    p.write(
        "app/more.py",
        "from app.slow import load\n\n\nasync def more():\n    load()\n",
    );
    let text = prompt(
        &p,
        &[
            "--baseline",
            "b.toml",
            "--touched",
            "app/slow.py",
            "--generate-prompt",
        ],
    );
    let diagnostics = section(&text, "Diagnostics");
    assert!(
        diagnostics.starts_with(
            "`heki check` reported 1 diagnostic(s) in 5 file(s), among the reports the baseline \
             does not allow that touch the touched files:\n\n```text\napp/more.py:5:5: EFF101 "
        ),
        "{diagnostics}"
    );
}

/// Every file below `dir` with its contents.
fn tree(dir: &std::path::Path) -> BTreeSet<(String, Vec<u8>)> {
    let mut out = BTreeSet::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(tree(&path));
        } else {
            out.insert((path.display().to_string(), std::fs::read(&path).unwrap()));
        }
    }
    out
}

#[test]
fn the_prompt_writes_no_file_and_does_not_combine_with_the_options_that_do() {
    let p = configured("prompt_no_writes");
    p.write(
        "pyproject.toml",
        &format!("{CONFIG}\n[tool.heki.lint.severity]\nOPT101 = \"error\"\n"),
    );
    let before = tree(&p.dir);
    prompt(&p, &["--generate-prompt", "--extend-select", "MUT103"]);
    prompt_json(&p, &["--generate-prompt"]);
    assert_eq!(tree(&p.dir), before);
    for option in ["--fix", "--diff", "--watch", "--update-baseline"] {
        let (code, out, err) = p.heki(&["check", option, "--generate-prompt"]);
        assert_eq!((code, out.as_str()), (2, ""), "{option}: {err}");
        assert!(err.contains("cannot be used with"), "{option}: {err}");
    }
    assert_eq!(tree(&p.dir), before);
    // A configuration error is an error, as for `heki check`.
    let (code, out, err) = p.heki(&["check", "--select", "NOPE1", "--generate-prompt"]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(err.contains("unknown rule selector `NOPE1`"), "{err}");
}
