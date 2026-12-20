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
//! - Configuration errors, for `heki check` and `heki inspect --walk`: no home, no mirrors, a
//!   parameter the function does not have, a function without a parameter to hand the document
//!   to, a home that is neither a name nor a table.
//! - Constants of each kind (a boolean, an integer, a list) decide the branches they test.
//! - An open walk (a variable holding more places than heki follows) compares nothing, and
//!   `heki inspect --walk` says so, as it does for a home naming no function.
//! - A mirror reading a container but not its items, or nothing at all.
//! - A helper two calls reach, the awaited result of a coroutine, a recursive call that hands
//!   nothing to `ends-at` (not compared), and `per-file-ignores` turning the rule off in a
//!   mirror's file.
//! - Every way of reading a place heki follows, listed by `heki inspect --walk`.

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
        // Without a name, the contract is named by its home's function.
        (
            "[[tool.heki.walk-mirrors]]\nhome = \"pkg.m.f\"\n",
            "walk-mirrors `pkg.m.f` sets no `mirrors`",
        ),
        (
            "[[tool.heki.walk-mirrors]]\nname = \"w\"\nhome = 3\nmirrors = [\"pkg.m.f\"]\n",
            "expected a function's dotted name, or a walk table",
        ),
        (
            "[[tool.heki.walk-mirrors]]\nname = \"w\"\nhome = \"pkg.m.f\"\nmirrors = [{ function = \"pkg.m.f\", document = \"raw\" }]\n",
            "walk-mirrors `w`: `pkg.m.f` has no parameter `raw`",
        ),
        (
            "[[tool.heki.walk-mirrors]]\nname = \"w\"\nhome = \"pkg.m.f\"\nmirrors = [\"pkg.m.g\"]\n",
            "walk-mirrors `w`: `pkg.m.g` takes no parameter to hand the document to",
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
            "def f(doc: dict) -> int:\n    return doc[\"a\"]\n\n\ndef g() -> int:\n    return 1\n",
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{config}: {stdout}{stderr}");
        assert!(stderr.contains(error), "{config}: {stderr}");
        let (code, stdout, stderr) = p.heki(&["inspect", "--walk", "w"]);
        assert_eq!(code, 2, "{config}: {stdout}{stderr}");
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
    let runs = |console: Vec<&str>| {
        for shown in console {
            let (command, expected) = shown.split_once('\n').unwrap();
            let args: Vec<&str> = command.trim_start_matches("$ heki ").split(' ').collect();
            let (_, stdout, stderr) = p.heki(&args);
            assert_eq!(stdout, expected, "{command}: {stderr}");
        }
    };
    runs(console);
    // The section on filters changes the mirror of the example.
    let filters = &page[page.find("### Filters").unwrap()..page.find("### References").unwrap()];
    let blocks: Vec<&str> = filters.split("```").skip(1).step_by(2).collect();
    let [mirror, shown] = blocks.as_slice() else {
        panic!("{blocks:?}")
    };
    p.write("pkg/stats.py", mirror.strip_prefix("python\n").unwrap());
    runs(vec![shown.strip_prefix("console\n").unwrap()]);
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

#[test]
fn shared_helpers_awaited_results_and_recursion_without_an_end() {
    let p = Project::new("walk_shared");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
per-file-ignores = { "pkg/other.py" = ["MUT209"] }

[[tool.heki.walk-mirrors]]
name = "shared"
home = "pkg.m.home"
mirrors = ["pkg.m.mirror", "pkg.other.partial"]
ends-at = ["pkg.m.emit"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r##"def emit(node: object) -> None:
    print(node)


def reset() -> None:
    print("reset")


def count(node: dict) -> int:
    return 1 + sum(count(child) for child in node["children"])


def shared(doc: dict) -> None:
    emit(doc["components"]["schemas"])


def via_a(doc: dict) -> None:
    shared(doc)


def via_b(doc: dict) -> None:
    shared(doc)


async def section(doc: dict) -> dict:
    return doc["paths"]


async def home(doc: dict) -> None:
    via_a(doc)
    via_b(doc)
    count(doc["tree"])
    paths = await section(doc)
    emit(paths["items"])
    emit({"info": doc["info"]})
    if "#/definitions" in doc["refs"]:
        reset()


def mirror(doc: dict) -> int:
    return len(doc["components"]["schemas"]) + len(doc["paths"]["items"])
"##,
    );
    p.write(
        "pkg/other.py",
        "def partial(doc: dict) -> int:\n    return len(doc[\"components\"][\"schemas\"])\n",
    );
    // `count` never hands a place to `emit`: `tree` is not compared. The dict `emit` is handed
    // holds no place heki follows.
    let (code, stdout, stderr) = p.heki(&["inspect", "--walk", "shared"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        "\
walk-mirrors `shared`: home `pkg.m.home`
2 place(s) compared:
  components/schemas  pkg/m.py:14
  paths/items         pkg/m.py:34
mirror `pkg.m.mirror`: 0 place(s) not read
mirror `pkg.other.partial`: 1 place(s) not read
  paths  pkg/m.py:26
"
    );
    // `per-file-ignores` turns the rule off in `pkg/other.py`.
    assert_eq!(targets(&p), Vec::<String>::new());
}

/// Each way a walk reads a place, from a function heki follows: subscripts with constant,
/// iterated and unknown keys, slices and indexes, membership tests, the methods of dicts and
/// strings, builtins and library calls taking or giving items, tuples, lists, generators,
/// project calls and their results, a branch a default argument rules out, and the depth heki
/// follows a place to.
const CONSTRUCTS: &str = r##"import copy
import itertools
from typing import cast

KEY = "named"


def a_first(doc: dict) -> object:
    return doc["shared"]


def log(doc: dict) -> None:
    print("walked")


def make(doc: dict) -> dict:
    return {}


def pairs(doc: dict):
    yield doc["yielded"]
    yield from doc["yielded_from"]


def describe(kind: str, version: int = 3) -> str:
    return kind


def take(items: list, pair: tuple, kind: str) -> object:
    return items[0]["listed"], pair[1]["paired"]


def walk(doc: dict, kind: str = "openapi", callback=None, *args, **kw) -> list:
    if not doc:
        return []
    out = [doc["shared"], a_first(doc)]
    if kind == "swagger":
        node = doc["definitions"]
    else:
        node = doc["components"]
    out.append(node["schemas"])
    key = "picked" if kind else "other"
    out.append(doc[key])
    out.append(doc[KEY]["by_constant"])
    index = 0 if kind else 1
    out.append(doc[index])
    for name in doc["paths"]:
        out.append(doc["paths"][name]["summary"])
    out.append(doc["defs"][doc["ref"]["$ref"]])
    out.append(doc["items"][1:])
    pair = (doc["left"], doc["right"])
    out.append(pair[-1]["last"])
    out.append(pair[0]["first"])
    out.append(doc["list"][0]["head"])
    if "servers" in doc:
        out.append({"url": doc["servers"]})
    out.append([1, 2])
    for v in [doc["l1"], doc["l2"]]:
        out.append(v["in_list"])
    for v in (doc["t1"], doc["t2"]):
        out.append(v["in_tuple"])
    merged = doc["base"] | doc["extra"]
    out.append(merged["merged"])
    out.append(doc.get("got", doc["fallback"]))
    out.append(doc.pop("popped"))
    out.append(doc.setdefault("set", {}))
    for k, v in doc["props"].items():
        out.append(v["prop_type"])
    for v in doc["vals"].values():
        out.append(v["val_type"])
    out.append(list(doc["keys"].keys()))
    out.append(doc["title"].lower())
    out.append(doc["tags"].count("x"))
    out.append("x".upper())
    out.append(len(doc["sized"]))
    out.append(max(doc["versions"])["number"])
    out.append(sorted(doc["sorted"]))
    out.append(dict(doc["info"])["contact"])
    out.append(cast(dict, doc["cast"])["license"])
    out.append(copy.deepcopy(doc["copied"])["deep"])
    for i, e in enumerate(doc["enumerated"]):
        out.append(e["enum_item"])
    for a, b in zip(doc["za"], doc["zb"]):
        out.append(a["za_item"])
    out.append(next(iter(doc["first_of"]))["next_item"])
    for c in itertools.chain(doc["c1"], doc["c2"]):
        out.append(c["chained"])
    out.append(sum(1 for x in doc["counted"] if x["flag"]))
    if callback:
        callback(doc["called_back"])
    log(doc["logged"])
    out.append(make(doc)["made"])
    for y in pairs(doc):
        out.append(y["from_generator"])
    describe(kind)
    out.append(take([doc["to_list"]], (doc["p0"], doc["p1"]), "openapi"))
    deep = doc["d1"]["d2"]["d3"]["d4"]["d5"]["d6"]["d7"]["d8"]["d9"]["d10"]["d11"]["d12"]["d13"]
    out.append(deep["d14"]["d15"]["d16"]["d17"])
    out.append(below(deep["d14"]["d15"]))
    return out


def below(node: dict) -> object:
    return node["e16"]["e17"]


def everything(node: object) -> None:
    if isinstance(node, dict):
        for value in node.values():
            everything(value)
"##;

#[test]
fn every_way_of_reading_a_place_is_listed() {
    let p = Project::new("walk_constructs");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "constructs"
home = "pkg.m.walk"
mirrors = ["pkg.m.everything"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", CONSTRUCTS);
    let (code, stdout, stderr) = p.heki(&["inspect", "--walk", "constructs"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        "\
walk-mirrors `constructs`: home `pkg.m.walk`
111 place(s) compared:
  base                                                    pkg/m.py:62
  base/merged                                             pkg/m.py:63
  c1                                                      pkg/m.py:86
  c1/*                                                    pkg/m.py:86
  c1/*/chained                                            pkg/m.py:87
  c2                                                      pkg/m.py:86
  c2/*                                                    pkg/m.py:86
  c2/*/chained                                            pkg/m.py:87
  cast                                                    pkg/m.py:79
  cast/license                                            pkg/m.py:79
  components                                              pkg/m.py:40
  components/schemas                                      pkg/m.py:41
  copied                                                  pkg/m.py:80
  copied/deep                                             pkg/m.py:80
  counted                                                 pkg/m.py:88
  counted/*                                               pkg/m.py:88
  counted/*/flag                                          pkg/m.py:88
  d1                                                      pkg/m.py:97
  d1/d2                                                   pkg/m.py:97
  d1/d2/d3                                                pkg/m.py:97
  d1/d2/d3/d4                                             pkg/m.py:97
  d1/d2/d3/d4/d5                                          pkg/m.py:97
  d1/d2/d3/d4/d5/d6                                       pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7                                    pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8                                 pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8/d9                              pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10                          pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11                      pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11/d12                  pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11/d12/d13              pkg/m.py:97
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11/d12/d13/d14          pkg/m.py:98
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11/d12/d13/d14/d15      pkg/m.py:98
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11/d12/d13/d14/d15/d16  pkg/m.py:98
  d1/d2/d3/d4/d5/d6/d7/d8/d9/d10/d11/d12/d13/d14/d15/e16  pkg/m.py:104
  definitions/schemas                                     pkg/m.py:41
  defs                                                    pkg/m.py:49
  enumerated                                              pkg/m.py:81
  enumerated/*                                            pkg/m.py:81
  enumerated/*/enum_item                                  pkg/m.py:82
  extra                                                   pkg/m.py:62
  extra/merged                                            pkg/m.py:63
  fallback                                                pkg/m.py:64
  first_of                                                pkg/m.py:85
  first_of/*                                              pkg/m.py:85
  first_of/*/next_item                                    pkg/m.py:85
  got                                                     pkg/m.py:64
  info                                                    pkg/m.py:78
  info/contact                                            pkg/m.py:78
  items                                                   pkg/m.py:50
  keys                                                    pkg/m.py:71
  keys/*                                                  pkg/m.py:71
  l1                                                      pkg/m.py:58
  l1/in_list                                              pkg/m.py:59
  l2                                                      pkg/m.py:58
  l2/in_list                                              pkg/m.py:59
  left                                                    pkg/m.py:51
  left/first                                              pkg/m.py:53
  list                                                    pkg/m.py:54
  list/*                                                  pkg/m.py:54
  list/*/head                                             pkg/m.py:54
  logged                                                  pkg/m.py:91
  other                                                   pkg/m.py:43
  p0                                                      pkg/m.py:30
  p0/paired                                               pkg/m.py:30
  p1                                                      pkg/m.py:30
  p1/paired                                               pkg/m.py:30
  paths                                                   pkg/m.py:47
  paths/*                                                 pkg/m.py:47
  paths/*/summary                                         pkg/m.py:48
  picked                                                  pkg/m.py:43
  popped                                                  pkg/m.py:65
  props                                                   pkg/m.py:67
  props/*                                                 pkg/m.py:67
  props/*/prop_type                                       pkg/m.py:68
  ref                                                     pkg/m.py:49
  ref/$ref                                                pkg/m.py:49
  right                                                   pkg/m.py:51
  right/last                                              pkg/m.py:52
  servers                                                 pkg/m.py:55
  set                                                     pkg/m.py:66
  shared                                                  pkg/m.py:9
  sized                                                   pkg/m.py:75
  sized/*                                                 pkg/m.py:75
  sorted                                                  pkg/m.py:77
  sorted/*                                                pkg/m.py:77
  t1                                                      pkg/m.py:60
  t1/in_tuple                                             pkg/m.py:61
  t2                                                      pkg/m.py:60
  t2/in_tuple                                             pkg/m.py:61
  tags                                                    pkg/m.py:73
  title                                                   pkg/m.py:72
  to_list                                                 pkg/m.py:30
  to_list/listed                                          pkg/m.py:30
  vals                                                    pkg/m.py:69
  vals/*                                                  pkg/m.py:69
  vals/*/val_type                                         pkg/m.py:70
  versions                                                pkg/m.py:76
  versions/*                                              pkg/m.py:76
  versions/*/number                                       pkg/m.py:76
  yielded                                                 pkg/m.py:21
  yielded/from_generator                                  pkg/m.py:94
  yielded_from                                            pkg/m.py:22
  yielded_from/*                                          pkg/m.py:22
  yielded_from/*/from_generator                           pkg/m.py:94
  za                                                      pkg/m.py:83
  za/*                                                    pkg/m.py:83
  za/*/za_item                                            pkg/m.py:84
  zb                                                      pkg/m.py:83
  zb/*                                                    pkg/m.py:83
  *                                                       pkg/m.py:44
  */by_constant                                           pkg/m.py:44
mirror `pkg.m.everything`: 0 place(s) not read
"
    );
    assert_eq!(targets(&p), Vec::<String>::new());
}

const FILTER_SPEC: &str = r#""""Facts of the document format, and walk steps the walkers share."""

from collections.abc import Iterator

OPERATION_METHODS = frozenset({"get", "put", "post", "delete", "patch", "query"})
IGNORED_HEADERS = frozenset({"accept", "content-type", "authorization"})


def path_items(doc: dict) -> Iterator[tuple[str, dict]]:
    for path, item in doc.get("paths", {}).items():
        if not path.startswith("x-"):
            yield path, item


def is_operation(method: str) -> bool:
    if method not in OPERATION_METHODS:
        return False
    return True


def kept_parameters(operation: dict) -> Iterator[dict]:
    for parameter in operation.get("parameters", []):
        if not (parameter.get("in") == "header" and parameter.get("name", "").lower() in IGNORED_HEADERS):
            yield parameter


def is_extension(key: str) -> bool:
    return key.startswith("x-")


def has_prefix(key: str, prefix: str) -> bool:
    return key.startswith(prefix)

"#;

const FILTER_HOME: &str = r#""""The home walk: a model for each parameter and response schema."""

from pkg.spec import IGNORED_HEADERS, OPERATION_METHODS, has_prefix


def write_model(schema: dict) -> None:
    print(schema)


def generate(doc: dict) -> None:
    for path, item in doc.get("paths", {}).items():
        if path.startswith("x-"):
            continue
        if not path.startswith("/"):
            raise ValueError(path)
        for method, operation in item.items():
            if method not in OPERATION_METHODS:
                continue
            for parameter in operation.get("parameters", []):
                if not isinstance(parameter, dict):
                    continue
                if parameter.get("in") == "header" and parameter.get("name", "").lower() in IGNORED_HEADERS:
                    continue
                write_model(parameter["schema"])
            for response in operation.get("responses", {}).values():
                write_model(response["schema"])
    for name, schema in doc.get("components", {}).get("schemas", {}).items():
        if has_prefix(name, "_"):
            continue
        write_model(schema)
"#;

const FILTER_MIRRORS: &str = r#""""Counts of what generate() writes."""

from pkg import spec
from pkg.spec import has_prefix, is_extension, is_operation, kept_parameters, path_items

_METHODS = ("get", "put", "post", "delete", "patch")


def count_models(doc: dict) -> int:
    count = 0
    for item in doc.get("paths", {}).values():
        for method, operation in item.items():
            if method in _METHODS:
                count += count_operation(operation)
    for name, schema in doc.get("components", {}).get("schemas", {}).items():
        if not has_prefix(name, "__"):
            count += "type" in schema
    return count


def count_operation(operation: dict) -> int:
    count = 0
    for parameter in operation.get("parameters", []):
        count += "schema" in parameter
    for response in operation.get("responses", {}).values():
        count += "schema" in response
    return count


def count_shared(doc: dict) -> int:
    count = 0
    for _path, item in path_items(doc):
        for method, operation in item.items():
            if not is_operation(method):
                continue
            count += sum(1 for parameter in kept_parameters(operation) if "schema" in parameter)
            count += sum(1 for response in operation.get("responses", {}).values() if "schema" in response)
    count += len([s for n, s in doc.get("components", {}).get("schemas", {}).items() if not has_prefix(n, "_")])
    return count


def count_by_module(doc: dict) -> int:
    count = 0
    for _path, item in spec.path_items(doc):
        for method, operation in item.items():
            if method in spec.OPERATION_METHODS:
                count += sum(1 for p in spec.kept_parameters(operation) if "schema" in p)
                count += sum(1 for r in operation.get("responses", {}).values() if "schema" in r)
    schemas = doc.get("components", {}).get("schemas", {})
    return count + len([s for n, s in schemas.items() if not spec.has_prefix(n, "_")])


def count_more(doc: dict) -> int:
    count = 0
    for path, item in doc.get("paths", {}).items():
        if is_extension(path):
            continue
        for method, operation in item.items():
            if method not in {"get", "put", "post", "delete", "patch", "query", "trace"}:
                continue
            for parameter in kept_parameters(operation):
                count += "schema" in parameter
            count += len([r for r in operation.get("responses", {}).values() if "schema" in r])
    schemas = doc.get("components", {}).get("schemas", {})
    count += len([schema for name, schema in schemas.items() if not has_prefix(name, prefix="_")])
    return count


_LOADED = tuple(method.lower() for method in spec.OPERATION_METHODS)


def count_loaded(doc: dict) -> int:
    count = 0
    for _path, item in path_items(doc):
        for method, operation in item.items():
            if method in _LOADED:
                count += sum(1 for p in kept_parameters(operation) if "schema" in p)
                count += sum(1 for r in operation.get("responses", {}).values() if "schema" in r)
    schemas = doc.get("components", {}).get("schemas", {})
    return count + len([s for n, s in schemas.items() if not has_prefix(n, "_")])
"#;

fn filter_project(name: &str, mirrors: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "model-count"
home = "pkg.generate.generate"
mirrors = {mirrors}
ends-at = ["pkg.generate.write_model"]
"#
        ),
    );
    p.write("pkg/__init__.py", "");
    p.write("pkg/spec.py", FILTER_SPEC);
    p.write("pkg/generate.py", FILTER_HOME);
    p.write("pkg/report.py", FILTER_MIRRORS);
    p
}

#[test]
fn a_mirror_without_the_homes_filters_is_reported_where_it_reads_the_keys() {
    let p = filter_project("walk_filters", r#"["pkg.report.count_models"]"#);
    let found = reports(&p);
    let shown: Vec<(u64, &str, &str)> = (found.iter())
        .map(|(_, line, target, message)| (*line, target.as_str(), message.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (
                11,
                r#"model-count:paths/*:path.startswith("x-")"#,
                r#"`count_models` iterates `paths` without the filter `generate` applies there: `path.startswith("x-")` (pkg/generate.py:12) (contract `model-count`)"#
            ),
            (
                13,
                "model-count:paths/*/*:method not in OPERATION_METHODS",
                "`count_models` tests `paths/*/*` with `method in _METHODS`, `generate` with `method not in OPERATION_METHODS` (pkg/generate.py:17): `query` is missing (contract `model-count`)"
            ),
            (
                15,
                r#"model-count:components/schemas/*:has_prefix(name, "_")"#,
                r#"`count_models` iterates `components/schemas` without the filter `generate` applies there: `has_prefix(name, "_")` (pkg/generate.py:28) (contract `model-count`)"#
            ),
            (
                23,
                r#"model-count:paths/*/*/parameters/*/in:parameter.get("in") == "header""#,
                r#"`count_models` iterates `paths/*/*/parameters` without the filter `generate` applies there: `parameter.get("in") == "header"` (pkg/generate.py:22) (contract `model-count`)"#
            ),
            (
                23,
                r#"model-count:paths/*/*/parameters/*/name:parameter.get("name", "").lower() in IGNORED_HEADERS"#,
                r#"`count_models` iterates `paths/*/*/parameters` without the filter `generate` applies there: `parameter.get("name", "").lower() in IGNORED_HEADERS` (pkg/generate.py:22) (contract `model-count`)"#
            ),
        ],
        "{found:#?}"
    );
    assert!(found.iter().all(|(path, ..)| path == "pkg/report.py"));
}

#[test]
fn shared_steps_predicates_and_more_members_apply_the_homes_filters() {
    // Through the shared generators, predicates returning the home's test or skipping on it, a
    // display of more members, a comprehension's condition, a constant passed by keyword, a set
    // whose members heki does not know (`_LOADED`). The home's raise-only test and its type guard
    // are no filters.
    let p = filter_project(
        "walk_filters_shared",
        r#"["pkg.report.count_shared", "pkg.report.count_by_module", "pkg.report.count_more", "pkg.report.count_loaded"]"#,
    );
    assert_eq!(reports(&p), []);
    let (code, stdout, stderr) = p.heki(&["inspect", "--walk", "model-count"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        r#"walk-mirrors `model-count`: home `pkg.generate.generate`
3 place(s) compared:
  components/schemas/*           pkg/generate.py:30
  paths/*/*/parameters/*/schema  pkg/generate.py:24
  paths/*/*/responses/*/schema   pkg/generate.py:26
5 filter(s) compared:
  components/schemas/*         has_prefix(name, "_")                                 pkg/generate.py:28
  paths/*                      path.startswith("x-")                                 pkg/generate.py:12
  paths/*/*                    method not in OPERATION_METHODS                       pkg/generate.py:17
  paths/*/*/parameters/*/in    parameter.get("in") == "header"                       pkg/generate.py:22
  paths/*/*/parameters/*/name  parameter.get("name", "").lower() in IGNORED_HEADERS  pkg/generate.py:22
mirror `pkg.report.count_shared`: 0 place(s) not read
mirror `pkg.report.count_by_module`: 0 place(s) not read
mirror `pkg.report.count_more`: 0 place(s) not read
mirror `pkg.report.count_loaded`: 0 place(s) not read
"#
    );
}

#[test]
fn no_filter_is_compared_where_the_mirror_misses_the_place_or_does_not_iterate() {
    // `count_paths` misses each operation's `parameters` (no filter of a parameter is compared
    // there) and reads `paths/*` only through a key it names, never iterating it.
    let p = filter_project("walk_filters_missing", r#"["pkg.counts.count_paths"]"#);
    p.write(
        "pkg/counts.py",
        r#"def count_paths(doc: dict) -> int:
    count = 0
    for item in doc.get("paths", {}).values():
        for operation in item.values():
            count += len(operation.get("responses", {}))
    return count + len(doc["paths"]["/pets"]) + len(doc.get("components", {}).get("schemas", {}))
"#,
    );
    assert_eq!(
        targets(&p),
        [
            "model-count:components/schemas/*:has_prefix(name, \"_\")",
            "model-count:paths/*/*/parameters",
            "model-count:paths/*/*/responses/*/schema",
            "model-count:paths/*/*:method not in OPERATION_METHODS",
            "model-count:paths/*:path.startswith(\"x-\")",
        ]
    );
}

#[test]
fn membership_captures_and_tested_keys_read_their_places() {
    let p = Project::new("walk_keys");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "pets"
home = "pkg.m.pets"
mirrors = ["pkg.m.contains_through_helper"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "public"
home = "pkg.m.public"
mirrors = ["pkg.m.public_too"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "names"
home = "pkg.m.names"
mirrors = ["pkg.m.captured"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "sections"
home = "pkg.m.sections"
mirrors = ["pkg.m.dispatch", "pkg.m.dispatch_on_case"]
ends-at = ["pkg.m.write"]
"#,
    );
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/m.py",
        r#"def write(value: object) -> None:
    print(value)


def pets(doc: dict) -> None:
    write(doc["paths"]["/pets"])


def names(doc: dict) -> None:
    for name in doc["names"]:
        write(doc["schemas"][name])


def sections(doc: dict) -> None:
    for key, value in doc["sections"].items():
        if key == "info":
            write(value["title"])
        elif key != "servers":
            continue
        else:
            write(value["url"])


def has(container: dict, key: str) -> bool:
    return key in container


def contains_through_helper(doc: dict) -> bool:
    return has(doc["paths"], key="/pets")


def public(doc: dict) -> None:
    for path, item in doc["paths"].items():
        if "/internal/" in path:
            continue
        write(item)


def public_too(doc: dict) -> None:
    for path, item in doc["paths"].items():
        if path.find("/internal/") != -1:
            continue
        write(item)


def captured(doc: dict) -> list:
    return list(doc["schemas"][name] for name in doc["names"])


def dispatch(doc: dict) -> list:
    out = []
    for key, value in doc["sections"].items():
        if key == "info":
            out.append(value["title"])
        if key == "server":
            out.append(value["url"])
    return out


def dispatch_on_case(doc: dict) -> list:
    out = []
    for key, value in doc["sections"].items():
        match key:
            case "info":
                out.append(value["title"])
            case "servers":
                out.append(value["url"])
    return out
"#,
    );
    let (code, stdout, stderr) = p.heki(&["inspect", "--walk", "sections"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        "\
walk-mirrors `sections`: home `pkg.m.sections`
2 place(s) compared:
  sections/info/title   pkg/m.py:17
  sections/servers/url  pkg/m.py:21
mirror `pkg.m.dispatch`: 1 place(s) not read
  sections/servers/url  pkg/m.py:21
mirror `pkg.m.dispatch_on_case`: 0 place(s) not read
"
    );
    assert_eq!(targets(&p), ["sections:sections/servers/url"]);
}

const SHAPES_TABLES: &str = r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "root"
home = "pkg.m.root"
mirrors = ["pkg.m.root_too"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "models"
home = "pkg.m.models"
mirrors = ["pkg.m.models_too", "pkg.m.models_all"]

[[tool.heki.walk-mirrors]]
name = "params"
home = "pkg.m.params"
mirrors = ["pkg.m.params_too"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "codes"
home = "pkg.m.codes"
mirrors = ["pkg.m.codes_too"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "per-path"
home = "pkg.m.per_path"
mirrors = [{ function = "pkg.m.summary", at = ["paths", "*"] }]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "sections"
home = "pkg.m.sections"
mirrors = ["pkg.m.sections_too"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "visible"
home = "pkg.m.visible"
mirrors = ["pkg.m.visible_too"]
ends-at = ["pkg.m.write"]
"#;

const SHAPES: &str = r#"def write(value: object) -> None:
    print(value)


def has_prefix(name: str, prefix: str) -> bool:
    return name.startswith(prefix)


def root(doc: dict) -> None:
    for key, value in doc.items():
        if key.startswith("x-"):
            continue
        write(value)


def root_too(doc: dict) -> None:
    for value in doc.values():
        write(value)


def models(doc: dict) -> dict:
    out = {}
    for name, schema in doc["schemas"].items():
        if name.endswith("Response"):
            continue
        if not name.startswith(("x-", "X-")):
            out[name] = schema
    return out


def models_too(doc: dict) -> dict:
    out = {}
    for name, schema in doc["schemas"].items():
        if not name.endswith(("Request", "Response")):
            out[name] = schema
    return out


def models_all(doc: dict) -> dict:
    out = {}
    for name, schema in doc["schemas"].items():
        if name.endswith(("Request", "Response")) or name.startswith(("x-", "X-", "_")):
            continue
        out[name] = schema
    return out


def params(doc: dict) -> None:
    for parameter in doc["parameters"]:
        if "header" == parameter.get("in"):
            continue
        if parameter.get("name") == parameter.get("alias"):
            continue
        if has_prefix(parameter.get("name", ""), "x-"):
            continue
        write(parameter["schema"])


def params_too(doc: dict, prefix: str) -> None:
    for parameter in doc["parameters"]:
        if parameter.get("in") in ("cookie", "header"):
            continue
        if parameter.get("in") == "path":
            continue
        if has_prefix(parameter.get("name", ""), prefix):
            continue
        write(parameter["schema"])


def codes(doc: dict) -> None:
    for item in doc["items"]:
        if item.get("code") not in (400, 404, 409):
            continue
        if item.get("enabled") not in (True, "yes"):
            continue
        write(item["body"])


def codes_too(doc: dict) -> None:
    for item in doc["items"]:
        if item.get("retry") in (404, 503):
            continue
        if item.get("code") in (400, 404):
            if item.get("enabled") == "yes":
                write(item["body"])


def per_path(doc: dict) -> None:
    for path, item in doc["paths"].items():
        if path.startswith("x-"):
            continue
        write(item["summary"])


def summary(item: dict) -> None:
    write(item["summary"])


def sections(doc: dict) -> None:
    for key, value in doc["sections"].items():
        if key == "info":
            if value.get("kind") == "internal":
                continue
            write(value["title"])
        elif key == "tags":
            write(value["names"].items())
            for pair in value["groups"].items():
                write(pair)


def sections_too(doc: dict) -> None:
    for key, value in doc["sections"].items():
        match key:
            case "info":
                write(value["title"])
            case "tags":
                write(value["names"].items())
                for pair in value["groups"].items():
                    write(pair)


HIDDEN = ("_", ".")


def visible(doc: dict) -> None:
    for name, entry in doc["entries"].items():
        if name.startswith(HIDDEN):
            continue
        write(entry)


def visible_too(doc: dict) -> None:
    for name, entry in doc["entries"].items():
        if not name.startswith(HIDDEN):
            write(entry)
"#;

#[test]
fn filters_of_each_kind_are_compared_where_the_mirror_iterates() {
    // A filter of the document's own keys, suffixes and tuples of prefixes, a container filled
    // under a filter, a literal on the left of `==`, a test of two values (no filter), a
    // predicate the mirror hands a value heki does not know, members that are numbers or
    // booleans, a set of the mirror at another place sharing a member, a mirror handed each
    // item by its caller (no filter compared), a test of a value where a tested key fixes the
    // place (no filter), values that hold places in the code a tested key runs, and prefixes
    // held in a constant (no filter on either side).
    let p = Project::new("walk_filter_shapes");
    p.write("pyproject.toml", SHAPES_TABLES);
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", SHAPES);
    let found = reports(&p);
    let shown: Vec<(u64, &str, &str)> = (found.iter())
        .map(|(_, line, target, message)| (*line, target.as_str(), message.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (
                17,
                r#"root:*:key.startswith("x-")"#,
                r#"`root_too` iterates the document without the filter `root` applies there: `key.startswith("x-")` (pkg/m.py:11) (contract `root`)"#
            ),
            (
                33,
                r#"models:schemas/*:name.startswith(("x-", "X-"))"#,
                r#"`models_too` iterates `schemas` without the filter `models` applies there: `name.startswith(("x-", "X-"))` (pkg/m.py:26) (contract `models`)"#
            ),
            (
                83,
                r#"codes:items/*/code:item.get("code") not in (400, 404, 409)"#,
                r#"`codes_too` tests `items/*/code` with `item.get("code") in (400, 404)`, `codes` with `item.get("code") not in (400, 404, 409)` (pkg/m.py:72): `409` is missing (contract `codes`)"#
            ),
            (
                84,
                r#"codes:items/*/enabled:item.get("enabled") not in (True, "yes")"#,
                r#"`codes_too` tests `items/*/enabled` with `item.get("enabled") == "yes"`, `codes` with `item.get("enabled") not in (True, "yes")` (pkg/m.py:74): `True` is missing (contract `codes`)"#
            ),
        ],
        "{found:#?}"
    );
}

const TOGETHER_TABLES: &str = r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "typed"
home = "pkg.m.typed"
mirrors = ["pkg.m.typed_too", "pkg.m.typed_by_helper", "pkg.m.typed_only"]

[[tool.heki.walk-mirrors]]
name = "methods"
home = "pkg.m.methods"
mirrors = ["pkg.m.methods_and", "pkg.m.methods_less"]

[[tool.heki.walk-mirrors]]
name = "skips"
home = "pkg.m.skips"
mirrors = ["pkg.m.skips_ifs"]

[[tool.heki.walk-mirrors]]
name = "prefixes"
home = "pkg.m.prefixes"
mirrors = ["pkg.m.prefixes_or", "pkg.m.prefixes_less"]

[[tool.heki.walk-mirrors]]
name = "guarded"
home = "pkg.m.guarded"
mirrors = ["pkg.m.guarded_too", "pkg.m.unguarded"]
ends-at = ["pkg.m.write"]

[[tool.heki.walk-mirrors]]
name = "floats"
home = "pkg.m.floats"
mirrors = ["pkg.m.floats_too", "pkg.m.floats_less"]
ends-at = ["pkg.m.write"]
"#;

const TOGETHER: &str = r#"def write(value: object) -> None:
    print(value)


def keep(key: str, item: object) -> bool:
    return key.startswith("x-") or not isinstance(item, dict)


def typed(doc: dict) -> list:
    out = []
    for key, item in doc["paths"].items():
        if key.startswith("x-"):
            continue
        out.append(item["summary"])
    return out


def typed_too(doc: dict) -> list:
    out = []
    for key, item in doc["paths"].items():
        if key.startswith("x-") or not isinstance(item, dict):
            continue
        out.append(item["summary"])
    return out


def typed_by_helper(doc: dict) -> list:
    out = []
    for key, item in doc["paths"].items():
        if keep(key, item):
            continue
        out.append(item["summary"])
    return out


def typed_only(doc: dict) -> list:
    out = []
    for key, item in doc["paths"].items():
        if not isinstance(item, dict):
            continue
        out.append(item["summary"])
    return out


def methods(doc: dict) -> list:
    out = []
    for method, op in doc["ops"].items():
        if method not in ("get", "post"):
            continue
        out.append(op["id"])
    return out


def methods_and(doc: dict) -> list:
    out = []
    for method, op in doc["ops"].items():
        if method != "get" and method != "post":
            continue
        out.append(op["id"])
    return out


def methods_less(doc: dict) -> list:
    out = []
    for method, op in doc["ops"].items():
        if method != "get" and method != "put":
            continue
        out.append(op["id"])
    return out


def skips(doc: dict) -> list:
    out = []
    for method, op in doc["ops"].items():
        if method in ("get", "post"):
            continue
        out.append(op["id"])
    return out


def skips_ifs(doc: dict) -> list:
    out = []
    for method, op in doc["ops"].items():
        if method == "get":
            continue
        if method == "post":
            continue
        out.append(op["id"])
    return out


def prefixes(doc: dict) -> list:
    out = []
    for name, schema in doc["schemas"].items():
        if name.startswith(("x-", "X-")):
            continue
        out.append(schema["title"])
    return out


def prefixes_or(doc: dict) -> list:
    out = []
    for name, schema in doc["schemas"].items():
        if name.startswith("x-") or name.startswith("X-"):
            continue
        out.append(schema["title"])
    return out


def prefixes_less(doc: dict) -> list:
    out = []
    for name, schema in doc["schemas"].items():
        if name.startswith("x-") or name.endswith("X-"):
            continue
        out.append(schema["title"])
    return out


def guarded(doc: dict) -> None:
    for path, item in doc.get("paths", {}).items():
        if path.startswith("x-") or not isinstance(item, dict):
            continue
        for parameter in item.get("parameters", []):
            if isinstance(parameter, dict) and parameter.get("in") == "header":
                continue
            write(parameter["schema"])


def guarded_too(doc: dict) -> None:
    for path, item in doc.get("paths", {}).items():
        if not path.startswith("x-"):
            for parameter in item.get("parameters", []):
                if parameter.get("in") != "header":
                    write(parameter["schema"])


def unguarded(doc: dict) -> None:
    for path, item in doc.get("paths", {}).items():
        for parameter in item.get("parameters", []):
            write(parameter["schema"])


def above(item: dict, minimum: float) -> bool:
    return item.get("score", 0) >= minimum


def floats(doc: dict) -> None:
    for item in doc["items"]:
        if item.get("version") != 2.0:
            continue
        if item.get("level") not in (1.5, 2.5):
            continue
        if item.get("rate") not in (-1.5, 0.5) or not above(item, 2.0):
            continue
        write(item["body"])


def floats_too(doc: dict) -> None:
    low = -1.5
    for item in doc["items"]:
        if item.get("rate") != 0.5 and item.get("rate") != low:
            continue
        if item.get("version") == 2 and item.get("level") in (1.5, 2.5) and above(item, 2):
            write(item["body"])


def floats_less(doc: dict) -> None:
    for item in doc["items"]:
        if item.get("version") in (2.0, 3.0) and item.get("rate") == 0.5:
            if item.get("level") in (1.5,) and above(item, 2.0):
                write(item["body"])
"#;

#[test]
fn the_tests_of_one_place_count_together_and_a_type_test_keeps_the_others() {
    // A type test is no filter, and the tests beside it in its condition (or in a predicate's
    // result) are: a mirror writing the home's test with one is not reported, one with only the
    // type test is, and a home's test beside one is compared. A mirror's tests of one place make
    // a set together: `!=` joined by `and`, two `if` statements, two `startswith` joined by `or`.
    // One lacking a member or a prefix is reported. Float literals are members, `2.0` the same
    // as `2`, `-1.5` and a local holding it too, and a float handed to a predicate is no
    // constant of it.
    let p = Project::new("walk_filters_together");
    p.write("pyproject.toml", TOGETHER_TABLES);
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", TOGETHER);
    let found = reports(&p);
    let shown: Vec<(u64, &str, &str)> = (found.iter())
        .map(|(_, line, target, message)| (*line, target.as_str(), message.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (
                38,
                r#"typed:paths/*:key.startswith("x-")"#,
                r#"`typed_only` iterates `paths` without the filter `typed` applies there: `key.startswith("x-")` (pkg/m.py:12) (contract `typed`)"#
            ),
            (
                66,
                r#"methods:ops/*:method not in ("get", "post")"#,
                r#"`methods_less` tests `ops/*` with `method != "get"`, `methods` with `method not in ("get", "post")` (pkg/m.py:48): `post` is missing (contract `methods`)"#
            ),
            (
                112,
                r#"prefixes:schemas/*:name.startswith(("x-", "X-"))"#,
                r#"`prefixes_less` iterates `schemas` without the filter `prefixes` applies there: `name.startswith(("x-", "X-"))` (pkg/m.py:95) (contract `prefixes`)"#
            ),
            (
                138,
                r#"guarded:paths/*:path.startswith("x-")"#,
                r#"`unguarded` iterates `paths` without the filter `guarded` applies there: `path.startswith("x-")` (pkg/m.py:121) (contract `guarded`)"#
            ),
            (
                139,
                r#"guarded:paths/*/parameters/*/in:parameter.get("in") == "header""#,
                r#"`unguarded` iterates `paths/*/parameters` without the filter `guarded` applies there: `parameter.get("in") == "header"` (pkg/m.py:124) (contract `guarded`)"#
            ),
            (
                169,
                r#"floats:items/*/rate:item.get("rate") not in (-1.5, 0.5)"#,
                r#"`floats_less` tests `items/*/rate` with `item.get("rate") == 0.5`, `floats` with `item.get("rate") not in (-1.5, 0.5)` (pkg/m.py:153): `-1.5` is missing (contract `floats`)"#
            ),
            (
                170,
                r#"floats:items/*/level:item.get("level") not in (1.5, 2.5)"#,
                r#"`floats_less` tests `items/*/level` with `item.get("level") in (1.5,)`, `floats` with `item.get("level") not in (1.5, 2.5)` (pkg/m.py:151): `2.5` is missing (contract `floats`)"#
            ),
        ],
        "{found:#?}"
    );
}

const UNKNOWN_TABLES: &str = r#"[project]
name = "t"

[[tool.heki.walk-mirrors]]
name = "versions"
home = "pkg.m.versions"
mirrors = [
    "pkg.m.module_constant",
    "pkg.m.unpacked",
    "pkg.m.extended",
    "pkg.m.added_to",
    "pkg.m.combined",
    "pkg.m.restricted",
    "pkg.m.snapshot",
    "pkg.m.frozen_after",
    "pkg.m.late",
    "pkg.m.snapshot_unknown",
    "pkg.m.late_unknown",
    "pkg.m.fresh",
    "pkg.m.updated",
    "pkg.m.appended_source",
    "pkg.m.subtracted",
    "pkg.m.difference",
    "pkg.m.intersected",
    "pkg.m.common",
    "pkg.m.repeated",
    "pkg.m.plus_list",
    "pkg.m.ored",
    "pkg.m.joined",
    "pkg.m.stored",
    "pkg.m.differed",
    "pkg.m.branch",
    "pkg.m.loop",
    "pkg.m.frozen",
    "pkg.m.starred",
    "pkg.m.fewer",
    "pkg.m.printed",
    "pkg.m.listed",
    "pkg.m.untested",
]

[[tool.heki.walk-mirrors]]
name = "offsets"
home = "pkg.m.offsets"
mirrors = ["pkg.m.offsets_plus", "pkg.m.offsets_less"]

[[tool.heki.walk-mirrors]]
name = "kinds"
home = "pkg.m.kinds"
mirrors = ["pkg.m.kinds_any", "pkg.m.kinds_untested"]

[[tool.heki.walk-mirrors]]
name = "grown"
home = "pkg.m.grown"
mirrors = ["pkg.m.grown_less", "pkg.m.grown_untested"]

[[tool.heki.walk-mirrors]]
name = "checked"
home = "pkg.m.checked"
mirrors = ["pkg.m.checked_too", "pkg.m.checked_untested"]
"#;

const UNKNOWN: &str = r#"LEGACY = 1.5
KIND = "b"


EXTRA = tuple(sorted({"c", "d"}))


def valid_kind(kind):
    return kind in (KIND, "c")


def versions(doc):
    for item in doc["items"]:
        if item["version"] in (1.5, 2, 3):
            print(item["body"])


def module_constant(doc):
    for item in doc["items"]:
        if item["version"] in (LEGACY, 2, 3):
            print(item["body"])


def unpacked(doc):
    legacy, current = 1.5, 2
    for item in doc["items"]:
        if item["version"] in (legacy, current, 3):
            print(item["body"])


def extended(doc):
    supported = {1.5, 2}
    supported.add(3)
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def added_to(doc, extra):
    supported = [1.5, 2]
    supported += extra
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def combined(doc):
    supported = {1.5, 2}
    supported.add(4)
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def restricted(doc):
    supported = {0, 1.5, 2}
    supported.discard(0)
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def snapshot(doc):
    supported = {1.5, 2}
    stable = frozenset(supported)
    supported.add(3)
    for item in doc["items"]:
        if item["version"] in stable:
            print(item["body"])


def frozen_after(doc):
    supported = {1.5, 2}
    supported.add(3)
    stable = frozenset(supported)
    for item in doc["items"]:
        if item["version"] in stable:
            print(item["body"])


def late(doc):
    supported = {1.5, 2}
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])
    supported.add(3)


def snapshot_unknown(doc, extra):
    current = {1.5, 2}
    stable = frozenset(current)
    current.update(extra)
    print(current)
    for item in doc["items"]:
        if item["version"] in stable:
            print(item["body"])


def late_unknown(doc, extra):
    supported = {1.5, 2}
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])
    supported.update(extra)
    print(supported)


def fresh(doc):
    for item in doc["items"]:
        supported = {1.5, 2}
        if item["version"] in supported:
            print(item["body"])
        supported.add(3)
        print(supported)


def updated(doc):
    supported = {1.5}
    supported.update({2}, [4])
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def appended_source(doc):
    more = [2]
    more.append(3)
    supported = {1.5}
    supported.update(more)
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def subtracted(doc):
    supported = {1.5, 2, 3}
    supported -= {3}
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def difference(doc):
    supported = {1.5, 2, 3, 4} - {4}
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def intersected(doc, other):
    supported = {1.5, 2} & other
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def common(doc):
    supported = {1.5, 2, 3} & {1.5, 2, 4}
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def repeated(doc):
    supported = 2 * [1.5, 2]
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def plus_list(doc):
    supported = [1.5, 2]
    supported += [4]
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def ored(doc):
    supported = {1.5, 2} | {3}
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def joined(doc):
    supported = [1.5]
    supported.extend([2, 3])
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def stored(doc):
    supported = [1.5, 2, 0]
    supported[2] = 3
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def differed(doc, other):
    supported = {1.5, 2}
    supported.symmetric_difference_update(other)
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def branch(doc, preview=False):
    latest = 3
    if preview:
        latest = 4
    for item in doc["items"]:
        if item["version"] in (1.5, 2, latest):
            print(item["body"])


def loop(doc, seen):
    latest = 2.0
    for version in seen:
        latest = max(latest, version)
    for item in doc["items"]:
        if item["version"] in (1.5, 2, latest):
            print(item["body"])


def frozen(doc):
    supported = frozenset((LEGACY, 2, 3))
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def starred(doc, extra):
    for item in doc["items"]:
        if item["version"] in (1.5, *extra):
            print(item["body"])


def fewer(doc):
    for item in doc["items"]:
        if item["version"] in (1.5, 2):
            print(item["body"])


def printed(doc):
    supported = (1.5, 2)
    print(supported)
    print("%s %s" % supported)
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def listed(doc):
    supported = [1.5, 2]
    print(len(supported))
    for item in doc["items"]:
        if item["version"] in supported:
            print(item["body"])


def untested(doc):
    for item in doc["items"]:
        print(item["version"], item["body"])


def offsets(doc):
    return [row["id"] for row in doc["rows"] if row["offset"] in (-1, 1)]


def offsets_plus(doc):
    return [row["id"] for row in doc["rows"] if row["offset"] in (-1, +1)]


def offsets_less(doc):
    return [row["id"] for row in doc["rows"] if row["offset"] in (-1, +2)]


def kinds(doc):
    for item in doc["items"]:
        if item["kind"] in (KIND, "c"):
            print(item["body"])


def kinds_any(doc):
    for item in doc["items"]:
        if item["kind"] == "x":
            print(item["body"])


def kinds_untested(doc):
    for item in doc["items"]:
        print(item["kind"], item["body"])


def grown(doc):
    kinds = ["a", "b"]
    kinds.extend(EXTRA)
    for item in doc["items"]:
        if item["kind"] in kinds:
            print(item["body"])


def grown_less(doc):
    for item in doc["items"]:
        if item["kind"] in ("a",):
            print(item["body"])


def grown_untested(doc):
    for item in doc["items"]:
        print(item["kind"], item["body"])


def checked(doc):
    for item in doc["items"]:
        if valid_kind(item["kind"]):
            print(item["body"])


def checked_too(doc):
    for item in doc["items"]:
        if valid_kind(item["kind"]):
            print(item["body"])


def checked_untested(doc):
    for item in doc["items"]:
        print(item["kind"], item["body"])
"#;

#[test]
fn a_set_heki_does_not_know_every_member_of_matches_any_test_of_membership() {
    // In a mirror, a display holding a value heki does not know as a literal (a constant of the
    // module, an unpacked name, a name bound in a branch or a loop, `*extra`), a list or a set the
    // function adds another value to (`+= extra`, an item store) and `frozenset` of such a display
    // make any test of membership: no mirror testing one is reported. The literals added on a path
    // to the test (`add`, `extend`, `update`, `+=` and `|` with displays, and what those displays
    // gain by `append`) are members, and those (known or not) added after a snapshot, after the
    // loop or before the display is made again are not, a removal adds none, and `-` with a
    // display leaves out its literals: a mirror lacking a member is reported with it, as one
    // testing a tuple handed to a call or formatted with `%`, a list only read, `&` with a set
    // handed in or another display, `2 * [...]`, or a unary plus. A home's display holding another value is no
    // filter, and its list is compared by the display it starts with. A predicate returning only a
    // test of an unknown display is compared by its name.
    let p = Project::new("walk_filters_unknown");
    p.write("pyproject.toml", UNKNOWN_TABLES);
    p.write("pkg/__init__.py", "");
    p.write("pkg/m.py", UNKNOWN);
    let found = reports(&p);
    let shown: Vec<(u64, &str, &str)> = (found.iter())
        .map(|(_, line, target, message)| (*line, target.as_str(), message.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (
                51,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`combined` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                59,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`restricted` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                68,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`snapshot` tests `items/*/version` with `item["version"] in stable`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                84,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`late` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                95,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`snapshot_unknown` tests `items/*/version` with `item["version"] in stable`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                102,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`late_unknown` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                111,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`fresh` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                121,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`updated` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                139,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`subtracted` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                153,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`intersected` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                160,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`common` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                167,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`repeated` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                175,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`plus_list` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                243,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`fewer` tests `items/*/version` with `item["version"] in (1.5, 2)`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                252,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`printed` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                260,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`listed` tests `items/*/version` with `item["version"] in supported`, `versions` with `item["version"] in (1.5, 2, 3)` (pkg/m.py:14): `3` is missing (contract `versions`)"#
            ),
            (
                265,
                r#"versions:items/*/version:item["version"] in (1.5, 2, 3)"#,
                r#"`untested` iterates `items` without the filter `versions` applies there: `item["version"] in (1.5, 2, 3)` (pkg/m.py:14) (contract `versions`)"#
            ),
            (
                278,
                r#"offsets:rows/*/offset:row["offset"] in (-1, 1)"#,
                r#"`offsets_less` tests `rows/*/offset` with `row["offset"] in (-1, +2)`, `offsets` with `row["offset"] in (-1, 1)` (pkg/m.py:270): `1` is missing (contract `offsets`)"#
            ),
            (
                308,
                r#"grown:items/*/kind:item["kind"] in kinds"#,
                r#"`grown_less` tests `items/*/kind` with `item["kind"] in ("a",)`, `grown` with `item["kind"] in kinds` (pkg/m.py:302): `b` is missing (contract `grown`)"#
            ),
            (
                313,
                r#"grown:items/*/kind:item["kind"] in kinds"#,
                r#"`grown_untested` iterates `items` without the filter `grown` applies there: `item["kind"] in kinds` (pkg/m.py:302) (contract `grown`)"#
            ),
            (
                330,
                r#"checked:items/*/kind:valid_kind(item["kind"])"#,
                r#"`checked_untested` iterates `items` without the filter `checked` applies there: `valid_kind(item["kind"])` (pkg/m.py:319) (contract `checked`)"#
            ),
        ],
        "{found:#?}"
    );
}

/// Predicates, functions that only return the result of one, and functions that do more.
const PREDICATES: &str = r#"import functools
import re
import sys

EXTENSIONS = "extension"
PRIVATE = "private"
PUBLIC = False
FLAGS = (False,)
OPTIONS = {"public": False}


def is_extension(key):
    return key.startswith("x-")


def is_private(key):
    return key.startswith("_")


def wrapped(key):
    return is_extension(key)


def wrapped_twice(key):
    return wrapped(key)


def is_path(key):
    return not is_extension(key)


def either(key):
    return is_extension(key) or is_private(key)


def wraps_either(key):
    return either(key)


def long_extension(key):
    return is_extension(key) and key.isupper()


def wraps_long(key):
    return long_extension(key)


def is_text(key):
    return isinstance(key, str) and key.isupper()


def wraps_text(key):
    return is_text(key)


def starts(key, prefix):
    return key.startswith(prefix)


def starts_extension(key):
    return starts(key, "x-")


def starts_private(key):
    return starts(key, "_")


def skips(key, *, public=True):
    if public:
        return is_extension(key)
    return key.startswith("_")


def skips_as(key, public):
    return skips(key, public=public)


def skips_by(key, public=True):
    return skips(key, public=public)


skips_private = functools.partial(skips_by, public=False)


def skips_for(key, public=PUBLIC):
    return skips(key, public=public)


def by_mode(key, mode):
    if mode == "private":
        return key.startswith("_")
    return mode == "extension" and key.startswith("x-")


def extension_mode(key):
    return by_mode(key, "extension")


def mode_as(key, mode):
    return by_mode(key, mode)


def early(key):
    if key.startswith("x-"):
        return True
    return False


def ping(key):
    return pong(key)


def pong(key):
    return ping(key)


def excluded(key, *prefixes):
    return key.startswith("x-") or key.startswith(prefixes)


def skip_listed(key):
    return excluded(key, "_", ".")


def flagged(key, **flags):
    return key.startswith("x-") or flags.get("private") and key.startswith("_")


def skip_private(key):
    return flagged(key, private=True)


def overwritten(key, enabled):
    result = is_extension(key)
    if not enabled:
        result = key.startswith("_")
    return result


def stripped(key):
    key = key.removeprefix("x-")
    return is_extension(key)


def squeezed(key):
    return is_extension(re.sub("-+", "-", key))


def warns(key):
    print(is_extension(key))
    return is_private(key)


if sys.version_info < (3, 8):

    def versioned(key):
        return is_extension(key)

else:

    def versioned(key):
        return key.startswith("_")


class Keys:
    def is_public(self):
        return False

    def skip(self, key):
        return self._extension(key)

    @staticmethod
    def _extension(key):
        return is_extension(key)

    def mirror(self, doc):
        for key, item in doc["items"].items():
            if self.skip(key):
                continue
            print(item["body"])


class Rules:
    def excludes(self, key):
        return self.hides(key)

    def hides(self, key):
        return is_extension(key)

    def walk(self, doc):
        for key, item in doc["items"].items():
            if self.hides(key):
                continue
            print(item["body"])


class PrivateRules(Rules):
    def hides(self, key):
        return key.startswith("_")


class Policy:
    def __init__(self, prefix):
        self.prefix = prefix

    def excluded(self, key):
        return key.startswith("x-") or key.startswith(self.prefix)

    def skip(self, key):
        return self.excluded(key)

    def walk(self, doc):
        for key, item in doc["items"].items():
            if self.skip(key):
                continue
            print(item["body"])

    def count(self, doc):
        for key, item in doc["items"].items():
            if self.excluded(key):
                continue
            print(item["body"])
"#;

#[test]
fn a_function_that_only_returns_a_calls_result_is_that_call() {
    // Each row: the home's test and the mirror's. In the first group both test the result of one
    // call, or the mirror makes the home's literal test, through functions that only return
    // another one's result: on either side, twice, negated, under an imported name, as a method,
    // and with constants handed on. A home making one filter through two calls has both made.
    let same = [
        ("wrapped(key)", "is_extension(key)"),
        ("is_extension(key)", "wrapped(key)"),
        (r#"key.startswith("x-")"#, "wrapped_twice(key)"),
        ("wrapped_twice(key)", "is_extension(key)"),
        ("wrapped_twice(key)", "is_path(key)"),
        ("not is_path(key)", "is_extension(key)"),
        ("is_extension(key)", "not is_path(key)"),
        ("renamed(key)", "is_extension(key)"),
        ("is_extension(key)", "renamed(key)"),
        ("wraps_either(key)", "either(key)"),
        ("either(key)", "wraps_either(key)"),
        ("wraps_long(key)", "long_extension(key)"),
        ("wraps_text(key)", "is_text(key)"),
        (r#"starts(key, "x-")"#, "starts_extension(key)"),
        ("starts_extension(key)", r#"starts(key, "x-")"#),
        ("skips_as(key, True)", "skips(key)"),
        ("skips_by(key)", "skips(key)"),
        ("skips(key)", "skips_by(key)"),
        ("skips_by(key, True)", "skips(key)"),
        (r#"key.startswith("x-")"#, "extension_mode(key)"),
        ("Keys().skip(key)", "is_extension(key)"),
        ("wrapped(key) or not is_path(key)", "is_extension(key)"),
        (
            r#"mode_as(key, "extension") or mode_as(key, "private")"#,
            r#"by_mode(key, "private") or by_mode(key, "extension")"#,
        ),
        ("early(key)", r#"key.startswith("x-")"#),
        ("ping(key)", "pong(key)"),
    ];
    // Its nearest neighbours: the mirror makes another test, or makes the call with another
    // constant, or through a function that does more than return it: one that returns more,
    // changes the result or the value it hands on, does not return it, or may run another
    // function for this version or this class. Or heki does not know an argument: one that
    // `*args` or `**kwargs` takes, a constant of the module, or the object of a method. Such an
    // argument is not the default of the parameter it is handed to, nor is one that unpacking, a
    // partial object or a method of another object gives.
    let other = [
        ("wrapped(key)", "is_private(key)", "is_extension(key)"),
        (
            "is_private(key)",
            "wrapped_twice(key)",
            r#"key.startswith("_")"#,
        ),
        ("not is_path(key)", "is_private(key)", "is_extension(key)"),
        (
            "is_extension(key)",
            "not is_private(key)",
            r#"key.startswith("x-")"#,
        ),
        ("either(key)", "wrapped(key)", "is_private(key)"),
        (
            "wraps_long(key)",
            "is_extension(key)",
            "long_extension(key)",
        ),
        ("wraps_text(key)", "isinstance(key, str)", "is_text(key)"),
        (
            r#"starts(key, "x-")"#,
            "starts_private(key)",
            r#"starts(key, "x-")"#,
        ),
        (
            "skips_as(key, False)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_by(key, PUBLIC)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_by(key, public=PUBLIC)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_by(key, *FLAGS)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_by(key, **OPTIONS)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_by(key, Keys().is_public())",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_private(key)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "skips_for(key, *FLAGS)",
            "skips(key)",
            "skips(key, public=public)",
        ),
        (
            "is_private(key)",
            "extension_mode(key)",
            r#"key.startswith("_")"#,
        ),
        (
            "is_extension(key)",
            "overwritten(key, False)",
            r#"key.startswith("x-")"#,
        ),
        (
            "is_extension(key)",
            "stripped(key)",
            r#"key.startswith("x-")"#,
        ),
        (
            "is_extension(key)",
            "squeezed(key)",
            r#"key.startswith("x-")"#,
        ),
        ("is_extension(key)", "warns(key)", r#"key.startswith("x-")"#),
        (
            "is_extension(key)",
            "versioned(key)",
            r#"key.startswith("x-")"#,
        ),
        (
            r#"mode_as(key, "extension") or mode_as(key, "private")"#,
            r#"by_mode(key, "extension")"#,
            "by_mode(key, mode)",
        ),
        ("early(key)", "is_private(key)", r#"key.startswith("x-")"#),
        (
            "skip_listed(key)",
            r#"excluded(key, "_")"#,
            r#"excluded(key, "_", ".")"#,
        ),
        (
            "skip_private(key)",
            "flagged(key, private=False)",
            "flagged(key, private=True)",
        ),
        (
            "mode_as(key, EXTENSIONS)",
            "by_mode(key, PRIVATE)",
            "by_mode(key, mode)",
        ),
        (
            r#"Policy("_").skip(key)"#,
            r#"Policy(".").excluded(key)"#,
            "self.excluded(key)",
        ),
        (
            "is_extension(key)",
            "PrivateRules().excludes(key)",
            r#"key.startswith("x-")"#,
        ),
    ];
    // The same test, which heki does not see: `is_extension` may return more than the tests heki
    // reads in it, so a home testing through a function around it is not compared by them.
    let open = [(
        "wrapped(key)",
        r#"key.startswith("x-")"#,
        "is_extension(key)",
    )];
    let names = "EXTENSIONS, FLAGS, Keys, OPTIONS, PRIVATE, PUBLIC, Policy, PrivateRules, by_mode, early, either, \
                 excluded, extension_mode, flagged, is_extension, is_path, is_private, is_text, \
                 long_extension, mode_as, overwritten, ping, pong, skip_listed, skip_private, \
                 skips, skips_as, skips_by, skips_for, skips_private, squeezed, starts, starts_extension, starts_private, stripped, \
                 versioned, warns, wrapped, wrapped_twice, wraps_either, wraps_long, wraps_text";
    let mut walks = format!(
        "from pkg.predicates import {names}\nfrom pkg.predicates import wrapped as renamed\n"
    );
    let mut tables = "[project]\nname = \"t\"\n".to_owned();
    let mut walk = |name: &str, test: &str| {
        walks += &format!(
            "\n\ndef {name}(doc):\n    for key, item in doc[\"items\"].items():\n        if \
             {test}:\n            continue\n        print(item[\"body\"])\n"
        );
    };
    let mut table = |name: &str, home: &str, mirror: &str| {
        tables += &format!(
            "\n[[tool.heki.walk-mirrors]]\nname = \"{name}\"\nhome = \"{home}\"\nmirrors = \
             [\"{mirror}\"]\n"
        );
    };
    let same = same.map(|(home, mirror)| (home, mirror, None));
    let reported =
        (other.iter().chain(&open)).map(|&(home, mirror, test)| (home, mirror, Some(test)));
    let mut expected = Vec::new();
    for (at, (home, mirror, test)) in same.into_iter().chain(reported).enumerate() {
        let (home_at, mirror_at) = (format!("home{at:02}"), format!("mirror{at:02}"));
        walk(&home_at, home);
        walk(&mirror_at, mirror);
        table(
            &format!("row{at:02}"),
            &format!("pkg.walks.{home_at}"),
            &format!("pkg.walks.{mirror_at}"),
        );
        expected.extend(test.map(|test| format!("row{at:02}:items/*:{test}")));
    }
    for (name, test) in [
        ("same_method", "is_extension"),
        ("other_method", "is_private"),
    ] {
        walk(&format!("{name}_home"), &format!("{test}(key)"));
        table(
            name,
            &format!("pkg.walks.{name}_home"),
            "pkg.predicates.Keys.mirror",
        );
    }
    // A method a subclass overrides may make either test.
    table(
        "overridden",
        "pkg.predicates.Rules.walk",
        "pkg.walks.same_method_home",
    );
    expected.push("overridden:items/*:is_extension(key)".to_owned());
    expected.push(r#"overridden:items/*:key.startswith("_")"#.to_owned());
    // Two methods of one class test the result of a method of their object.
    table(
        "same_object",
        "pkg.predicates.Policy.walk",
        "pkg.predicates.Policy.count",
    );
    expected.push(r#"other_method:items/*:key.startswith("_")"#.to_owned());
    expected.sort();
    let p = Project::new("walk_filters_of_one_call");
    p.write("pyproject.toml", &tables);
    p.write("pkg/__init__.py", "");
    p.write("pkg/predicates.py", PREDICATES);
    p.write("pkg/walks.py", &walks);
    assert_eq!(targets(&p), expected);
}
