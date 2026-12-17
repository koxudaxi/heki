//! `MUT209` (`walk-mirrors`) end to end: the places a home walk reaches that a mirror does not
//! read, for documents handed down as values.
//!
//! - The docs page's worked example prints what the page shows, for `heki check` and `heki
//!   inspect --walk`.
//! - A parser with walk tables (`document`, `at`, `arguments`) and `ends-at`, its home reaching
//!   places through methods, a generator, a recursive call and a `$ref` on the way: a mirror
//!   that misses `headers`, `callbacks` and a parameter's `$ref` is reported once for each, at
//!   the first key it does not read. A mirror that reaches every place through a shared step
//!   module and a recursive walk, one that reads more, `ignore`, and the branches of another
//!   `arguments` value are not reported.
//! - Without `ends-at`, every place the home reads is compared.
//! - A call handed a `$ref` value is not followed.
//! - Configuration errors: no home, no mirrors, a parameter the function does not have.

mod common;

use common::{Project, repo_file};
use serde_json::Value;

const PARSER: &str = r#""""The home walk: a model for each schema the parser acquires."""


class Parser:
    def __init__(self) -> None:
        self.models: list[object] = []

    def parse_specification(self, raw: dict) -> None:
        self.walk_paths(raw.get("paths", {}), "paths")
        for schema in raw.get("components", {}).get("schemas", {}).values():
            self.acquire_schema(schema)

    def walk_paths(self, items: dict, scope: str) -> None:
        for item in items.values():
            for operation in item.values():
                self.walk_operation(operation)

    def walk_operation(self, operation: dict) -> None:
        for parameter in operation.get("parameters", []):
            if "$ref" in parameter:
                self.resolve(parameter["$ref"])
                continue
            self.acquire_schema(parameter["schema"])
        for response in operation.get("responses", {}).values():
            for media in response.get("content", {}).values():
                self.acquire_schema(media["schema"])
            for header in response.get("headers", {}).values():
                self.acquire_schema(header["schema"])
        for callback in operation.get("callbacks", {}).values():
            self.walk_paths(callback, "callbacks")

    def resolve(self, ref: str) -> None:
        self.models.append(ref)

    def acquire_schema(self, schema: dict) -> None:
        self.models.append(schema)
"#;

const RECOMMEND: &str = r#""""The recommender: counts the schemas the parser writes a model for."""


def measure_signals(document: dict, kind: str) -> dict[str, int]:
    counts = {"schemas": 0}
    if kind == "openapi":
        for item in document.get("paths", {}).values():
            for operation in item.values():
                count_operation(operation, counts)
        counts["schemas"] += len(document.get("components", {}).get("schemas", {}))
    elif kind == "swagger":
        for item in document.get("paths", {}).values():
            for operation in item.values():
                for response in operation.get("responses", {}).values():
                    counts["schemas"] += len(response.get("headers", {}))
    return counts


def count_operation(operation: dict, counts: dict[str, int]) -> None:
    for parameter in operation.get("parameters", []):
        counts["schemas"] += "schema" in parameter
    for response in operation.get("responses", {}).values():
        counts["schemas"] += sum(1 for media in response.get("content", {}).values() if "schema" in media)
"#;

const STEPS: &str = r#""""Walk steps the parser's readers share."""

from collections.abc import Iterator


def operations(items: dict) -> Iterator[dict]:
    for item in items.values():
        yield from item.values()
"#;

const RECOMMEND_OK: &str = r#""""Readers that reach every schema the parser acquires."""

from pkg.steps import operations


def count_path_items(items: dict) -> int:
    count = 0
    for operation in operations(items):
        count += count_operation(operation)
    return count


def count_operation(operation: dict) -> int:
    count = 0
    for parameter in operation.get("parameters", []):
        if "$ref" in parameter:
            continue
        count += "schema" in parameter
    for response in operation.get("responses", {}).values():
        for media in response.get("content", {}).values():
            count += "schema" in media and "example" in media
        for header in response.get("headers", {}).values():
            count += "schema" in header
    for callback in operation.get("callbacks", {}).values():
        count += count_path_items(callback)
    return count
"#;

const PARSER_TABLES: &str = r#"
[[tool.heki.walk-mirrors]]
name = "recommend-api"
home = "pkg.parser.Parser.parse_specification"
mirrors = [{ function = "pkg.recommend.measure_signals", arguments = { kind = "openapi" } }]
ends-at = ["pkg.parser.Parser.acquire_schema"]
message = "Count every schema the parser writes a model for."

[[tool.heki.walk-mirrors]]
name = "recommend-paths"
home = { function = "pkg.parser.Parser.walk_paths", document = "items", at = ["paths"], arguments = { scope = "paths" } }
mirrors = [{ function = "pkg.recommend_ok.count_path_items", at = ["paths"] }]
ends-at = ["pkg.parser.Parser.acquire_schema"]
"#;

fn parser_project(name: &str, tables: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n{tables}"),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/parser.py", PARSER);
    p.write("pkg/recommend.py", RECOMMEND);
    p.write("pkg/steps.py", STEPS);
    p.write("pkg/recommend_ok.py", RECOMMEND_OK);
    p
}

/// The `MUT209` reports of `heki check` on `p`: `(path, line, target, message)`.
fn reports(p: &Project) -> Vec<(String, u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--select", "MUT209", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{code}: {stdout}{stderr}");
    let all: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<_> = (all.iter())
        .filter(|d| d["rule_code"] == "MUT209")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    found
}

/// The targets of the `MUT209` reports on `p`, sorted.
fn targets(p: &Project) -> Vec<String> {
    let mut found: Vec<String> = (reports(p).into_iter())
        .map(|(_, _, target, _)| target)
        .collect();
    found.sort();
    found
}

#[test]
fn a_mirror_is_reported_once_for_each_place_it_misses_at_the_first_key_it_does_not_read() {
    let p = parser_project("walk_parser", PARSER_TABLES);
    let found = reports(&p);
    let shown: Vec<(&str, u64, &str)> = (found.iter())
        .map(|(path, line, target, _)| (path.as_str(), *line, target.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("pkg/recommend.py", 8, "recommend-api:paths/*/*/callbacks"),
            (
                "pkg/recommend.py",
                20,
                "recommend-api:paths/*/*/parameters/*/$ref"
            ),
            (
                "pkg/recommend.py",
                22,
                "recommend-api:paths/*/*/responses/*/headers"
            ),
        ],
        "{found:#?}"
    );
    let messages: Vec<&str> = found.iter().map(|(.., m)| m.as_str()).collect();
    assert_eq!(
        messages,
        [
            "`measure_signals` does not read `callbacks` of `paths/*/*`, which `Parser.parse_specification` reads (pkg/parser.py:29) (contract `recommend-api`)",
            "`measure_signals` does not read `$ref` of `paths/*/*/parameters/*`, which `Parser.parse_specification` reads (pkg/parser.py:20) (contract `recommend-api`)",
            "`measure_signals` does not read `headers` of `paths/*/*/responses/*`, which `Parser.parse_specification` reads (pkg/parser.py:27) (contract `recommend-api`)",
        ]
    );
}

#[test]
fn the_report_carries_the_contracts_help_and_the_homes_line() {
    let p = parser_project("walk_parser_help", PARSER_TABLES);
    let (code, stdout, stderr) = p.check(&["--select", "MUT209"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("Count every schema the parser writes a model for."),
        "{stdout}"
    );
    let (_, json, _) = p.check(&["--select", "MUT209", "--output-format", "json"]);
    let all: Vec<Value> = serde_json::from_str(&json).unwrap();
    let headers = (all.iter())
        .find(|d| d["target"] == "recommend-api:paths/*/*/responses/*/headers")
        .unwrap();
    let related = headers["related"].as_array().unwrap();
    assert_eq!(related.len(), 1, "{headers:#}");
    assert_eq!(related[0]["path"], "pkg/parser.py");
    assert_eq!(related[0]["line"], 27);
}

#[test]
fn constants_of_arguments_decide_the_branches_and_without_them_every_branch_counts() {
    // Without `kind`, the `swagger` branch reads the `headers` of each response, though not their
    // schemas: the first key missing is deeper.
    let tables = PARSER_TABLES.replace(
        r#"mirrors = [{ function = "pkg.recommend.measure_signals", arguments = { kind = "openapi" } }]"#,
        r#"mirrors = ["pkg.recommend.measure_signals"]"#,
    );
    let p = parser_project("walk_parser_all_kinds", &tables);
    assert_eq!(
        targets(&p),
        [
            "recommend-api:paths/*/*/callbacks",
            "recommend-api:paths/*/*/parameters/*/$ref",
            "recommend-api:paths/*/*/responses/*/headers/*/schema",
        ]
    );
    // `kind = "swagger"` walks no schema of `paths/*/*/parameters` nor `components`.
    let tables = PARSER_TABLES.replace(r#"kind = "openapi""#, r#"kind = "swagger""#);
    let p = parser_project("walk_parser_swagger", &tables);
    assert_eq!(
        targets(&p),
        [
            "recommend-api:components",
            "recommend-api:paths/*/*/callbacks",
            "recommend-api:paths/*/*/parameters",
            "recommend-api:paths/*/*/responses/*/content",
            "recommend-api:paths/*/*/responses/*/headers/*/schema",
        ]
    );
}

#[test]
fn ignore_leaves_out_a_place_and_everything_below_it() {
    let tables = PARSER_TABLES.replace(
        "message = \"Count every schema",
        "ignore = [[\"paths\", \"*\", \"*\", \"callbacks\"], [\"paths\", \"*\", \"*\", \"parameters\", \"*\", \"$ref\"]]\nmessage = \"Count every schema",
    );
    let p = parser_project("walk_parser_ignore", &tables);
    assert_eq!(targets(&p), ["recommend-api:paths/*/*/responses/*/headers"]);
}

#[test]
fn without_ends_at_every_place_the_home_reads_is_compared() {
    let tables = r#"
[[tool.heki.walk-mirrors]]
name = "all-reads"
home = "pkg.parser.Parser.parse_specification"
mirrors = [{ function = "pkg.recommend_ok.count_path_items", at = ["paths"] }]
"#;
    let p = parser_project("walk_parser_all_reads", tables);
    // The home reads `components`, which the mirror, handed `paths`, never sees.
    assert_eq!(targets(&p), ["all-reads:components"]);
}

#[test]
fn a_call_handed_a_reference_is_not_followed() {
    let p = Project::new("walk_reference");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "refs"
home = "pkg.m.home"
mirrors = ["pkg.m.mirror"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r#"def resolve(doc: dict, ref: str) -> dict:
    return doc["components"][ref.rsplit("/", 1)[1]]


def home(doc: dict) -> list:
    out = []
    for item in doc["items"]:
        if "$ref" in item:
            out.append(resolve(doc, item["$ref"])["type"])
        else:
            out.append(item["type"])
    return out


def mirror(doc: dict) -> list:
    return [item.get("$ref") or item["type"] for item in doc["items"]]
"#,
    );
    // `resolve` reads `components` of the document, but the place the reference names is its
    // own: nothing below `items/*/$ref` is the home's.
    assert_eq!(targets(&p), Vec::<String>::new());
}

#[test]
fn a_recursive_mirror_reaches_everything_below_where_it_calls_itself() {
    let p = Project::new("walk_recursive");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "tree"
home = "pkg.m.home"
mirrors = ["pkg.m.deep", "pkg.m.shallow"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r#"def home(node: dict) -> int:
    total = node["size"]
    for child in node["children"]:
        total += child["size"] + len(child["children"][0]["name"])
    return total


def deep(node: dict) -> int:
    return node["size"] + sum(deep(child) for child in node["children"])


def shallow(node: dict) -> int:
    return node["size"] + len(node["children"])
"#,
    );
    // `shallow` counts the children but reads nothing of them: two places below `children/*`.
    assert_eq!(
        targets(&p),
        ["tree:children/*/children", "tree:children/*/size"]
    );
}

#[test]
fn configuration_errors_name_the_contract() {
    let cases = [
        (
            "[[tool.heki.walk-mirrors]]\nname = \"w\"\nmirrors = [\"pkg.m.f\"]\n",
            "walk-mirrors `w` sets no `home`",
        ),
        (
            "[[tool.heki.walk-mirrors]]\nname = \"w\"\nhome = \"pkg.m.f\"\n",
            "walk-mirrors `w` sets no `mirrors`",
        ),
        (
            "[[tool.heki.walk-mirrors]]\nname = \"w\"\nhome = { function = \"pkg.m.f\", document = \"raw\" }\nmirrors = [\"pkg.m.f\"]\n",
            "walk-mirrors `w`: `pkg.m.f` has no parameter `raw`",
        ),
    ];
    for (i, (config, error)) in cases.iter().enumerate() {
        let p = Project::new(&format!("walk_config_{i}"));
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n{config}"),
        );
        p.write("pkg/__init__.py", "");
        p.write(
            "pkg/m.py",
            "def f(doc: dict) -> int:\n    return doc[\"a\"]\n",
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{config}: {stdout}{stderr}");
        assert!(stderr.contains(error), "{config}: {stderr}");
    }
}

#[test]
fn inspect_walk_lists_the_places_and_what_each_mirror_misses() {
    let p = parser_project("walk_parser_inspect", PARSER_TABLES);
    let (code, stdout, stderr) = p.heki(&["inspect", "--walk", "recommend-api"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        "\
walk-mirrors `recommend-api`: home `pkg.parser.Parser.parse_specification`
6 place(s) compared:
  components/schemas/*                    pkg/parser.py:11
  paths/*/*/callbacks/*                   pkg/parser.py:30
  paths/*/*/parameters/*/$ref             pkg/parser.py:20
  paths/*/*/parameters/*/schema           pkg/parser.py:23
  paths/*/*/responses/*/content/*/schema  pkg/parser.py:26
  paths/*/*/responses/*/headers/*/schema  pkg/parser.py:28
mirror `pkg.recommend.measure_signals`: 3 place(s) not read
  paths/*/*/callbacks            pkg/parser.py:29
  paths/*/*/parameters/*/$ref    pkg/parser.py:20
  paths/*/*/responses/*/headers  pkg/parser.py:27
"
    );
    let (code, _, stderr) = p.heki(&["inspect", "--walk", "nothing"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("no `walk-mirrors` contract is named `nothing`")
            && stderr.contains("`recommend-api`, `recommend-paths`"),
        "{stderr}"
    );
}

/// The worked example of `docs/contracts/walk-mirrors.md`: its files, its table, and the output
/// its console blocks show.
#[test]
fn the_docs_example_prints_what_the_page_shows() {
    let page = repo_file("docs/contracts/walk-mirrors.md");
    let example = &page[page.find("### Example").unwrap()..page.find("### Keys").unwrap()];
    let listing = &page[page.find("### Listing the places").unwrap()..];
    let p = Project::new("walk_docs_example");
    let mut console = Vec::new();
    for block in example
        .split("```")
        .skip(1)
        .step_by(2)
        .chain(listing.split("```").skip(1).step_by(2).take(1))
    {
        let (lang, body) = block.split_once('\n').unwrap();
        match lang {
            "python" => {
                let first = body.lines().next().unwrap();
                let path = first.trim_start_matches("# ").split(':').next().unwrap();
                p.write(path, body);
            }
            "toml" => {
                p.write(
                    "pyproject.toml",
                    &format!("[project]\nname = \"t\"\n\n{body}"),
                );
            }
            "console" => console.push(body),
            other => panic!("unexpected block {other}"),
        }
    }
    p.write("pkg/__init__.py", "");
    assert_eq!(console.len(), 2);
    for shown in console {
        let (command, expected) = shown.split_once('\n').unwrap();
        let args: Vec<&str> = command.trim_start_matches("$ heki ").split(' ').collect();
        let (_, stdout, stderr) = p.heki(&args);
        assert_eq!(stdout, expected, "{command}: {stderr}");
    }
}

#[test]
fn constants_of_each_kind_decide_the_branches() {
    let p = Project::new("walk_constants");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "narrow"
home = { function = "pkg.m.home", arguments = { strict = false, version = 2, kinds = [] } }
mirrors = ["pkg.m.mirror"]

[[tool.heki.walk-mirrors]]
name = "wide"
home = { function = "pkg.m.home", arguments = { strict = true, version = 3, kinds = ["x"] } }
mirrors = ["pkg.m.mirror"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r#"def home(doc: dict, strict: bool, version: int, kinds: frozenset) -> list:
    out = [doc["a"]]
    if strict:
        out.append(doc["b"])
    if version == 3:
        out.append(doc["c"])
    if kinds:
        out.append(doc["d"])
    return out


def mirror(doc: dict) -> list:
    return [doc["a"]]
"#,
    );
    assert_eq!(targets(&p), ["wide:b", "wide:c", "wide:d"]);
}

/// A function holding more places in one variable than heki follows.
fn wide_function() -> String {
    let mut f = String::from("def wide(doc: dict, k: int) -> object:\n    v = doc\n");
    for i in 0..70 {
        f.push_str(&format!("    if k == {i}:\n        v = doc[\"k{i}\"]\n"));
    }
    f.push_str("    return v[\"x\"]\n");
    f
}

#[test]
fn an_open_walk_compares_nothing_and_inspect_says_why() {
    let p = Project::new("walk_open");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "open-home"
home = "pkg.m.wide"
mirrors = ["pkg.m.narrow"]

[[tool.heki.walk-mirrors]]
name = "open-mirror"
home = "pkg.m.narrow"
mirrors = ["pkg.m.wide"]

[[tool.heki.walk-mirrors]]
name = "ghost"
home = "pkg.m.nothing"
mirrors = ["pkg.m.narrow"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        &format!(
            "{}\n\ndef narrow(doc: dict) -> object:\n    return doc[\"y\"]\n",
            wide_function()
        ),
    );
    assert_eq!(targets(&p), Vec::<String>::new());
    let walk = |name: &str| {
        let (code, stdout, stderr) = p.heki(&["inspect", "--walk", name]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        stdout
    };
    assert_eq!(
        walk("open-home"),
        "\
walk-mirrors `open-home`: home `pkg.m.wide`
  the home's walk reaches code heki does not follow to the end: nothing is compared
0 place(s) compared:
mirror `pkg.m.narrow`: 0 place(s) not read
"
    );
    assert_eq!(
        walk("open-mirror"),
        "\
walk-mirrors `open-mirror`: home `pkg.m.narrow`
1 place(s) compared:
  y  pkg/m.py:147
mirror `pkg.m.wide`: reads code heki does not follow to the end: nothing is reported
"
    );
    assert_eq!(
        walk("ghost"),
        "\
walk-mirrors `ghost`: names no function
0 place(s) compared:
mirror `pkg.m.narrow`: 0 place(s) not read
"
    );
    // A project without the contract kind names none.
    let bare = Project::new("walk_open_bare");
    bare.write("pyproject.toml", "[project]\nname = \"t\"\n");
    bare.write("pkg/__init__.py", "");
    let (code, _, stderr) = bare.heki(&["inspect", "--walk", "open-home"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("the configuration declares no `walk-mirrors` contract"),
        "{stderr}"
    );
}

#[test]
fn a_report_names_the_items_a_mirror_does_not_read_and_falls_back_to_its_name() {
    let p = Project::new("walk_items");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "items"
home = "pkg.m.home"
mirrors = ["pkg.m.present", "pkg.m.blind"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r#"def home(doc: dict) -> list:
    return [item["a"] for item in doc["items"]]


def present(doc: dict) -> bool:
    return doc["items"] is not None


def blind(doc: dict) -> int:
    return 0
"#,
    );
    let shown: Vec<(String, u64, String)> = (reports(&p).into_iter())
        .map(|(path, line, _, message)| (path, line, message))
        .collect();
    assert_eq!(
        shown,
        [
            (
                "pkg/m.py".to_owned(),
                6,
                "`present` does not read the keys or items of `items`, which `home` reads (pkg/m.py:2) (contract `items`)".to_owned()
            ),
            (
                "pkg/m.py".to_owned(),
                9,
                "`blind` does not read `items` of the document, which `home` reads (pkg/m.py:2) (contract `items`)".to_owned()
            ),
        ]
    );
}
