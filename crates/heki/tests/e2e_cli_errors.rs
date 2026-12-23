//! What the command line says when it cannot do what it was asked: one layout for every
//! failure (`error:`, where, the source line, `= help:`, `= docs:`), the help that names the
//! fix, and the documentation section that explains it (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

const BLOCKING: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

const SITE: &str = "https://heki.koxudaxi.dev/";

/// A project whose `pyproject.toml` holds `config` after its `[project]` table.
fn project(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write("a.py", BLOCKING).write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{config}"),
    );
    p
}

/// `heki <args>` fails with exit code 2, writes nothing to stdout, and prints lines starting
/// with `lines` (in this order) to stderr.
fn fails_with(p: &Project, args: &[&str], lines: &[&str]) {
    let (code, stdout, stderr) = p.heki(args);
    assert_eq!(code, 2, "{args:?}: {stdout}{stderr}");
    assert!(stdout.is_empty(), "{args:?}: {stdout}");
    let text = format!("\n{stderr}");
    let mut rest = text.as_str();
    for line in lines {
        let at = rest
            .find(&format!("\n{line}"))
            .unwrap_or_else(|| panic!("{args:?}: no line `{line}` in order in:\n{stderr}"));
        rest = &rest[at + 1 + line.len()..];
    }
}

fn docs(anchor: &str) -> String {
    format!("  = docs: {SITE}{anchor}")
}

/// Each configuration mistake names where it is, shows the line, says what to write instead,
/// and links the section of the configuration page about the key.
#[test]
fn configuration_errors_name_the_fix_and_the_section() {
    let lint = docs("configuration/#rule-selection-toolhekilint");
    let cases: &[(&str, &[&str])] = &[
        // A key of another table names its table, with a line to copy.
        (
            "[tool.heki]\nselect = [\"MUT\"]\n",
            &[
                "error: pyproject.toml:5:1: unknown key `select` in [tool.heki]",
                "5 | select = [\"MUT\"]",
                "  | ^",
                "  = help: `select` is a key of [tool.heki.lint]: move it there",
                "  = help: for example: `select = [\"EFF\", \"MUT101\"]`",
                &lint,
            ],
        ),
        // A key of other contracts in a contract: the tables it belongs in, and the keys this
        // one takes.
        (
            "[[tool.heki.import-boundaries]]\nname = \"x\"\ntargets = [\"pkg\"]\n",
            &[
                "error: pyproject.toml:6:1: unknown key `targets` in [[tool.heki.import-boundaries]]",
                "  = help: `targets` is a key of [[tool.heki.write-owners]], [[tool.heki.read-owners]], [[tool.heki.call-owners]], [[tool.heki.invalidation]]: move it there",
                "  = help: [[tool.heki.import-boundaries]] takes `allow-imports`, `baseline`, `entry-packages`, `exclude`, `fail`, `forbid-imports`, `importers`, `layers`, `message`, `module-reads`, `name`, `reach`, `relative-imports`, `type-checking`, `unresolved`, `unused-allowances`",
                &docs("configuration/#write-owners"),
            ],
        ),
        // A renamed table has no alias: the error names the new table.
        (
            "[[tool.heki.import-owners]]\nname = \"x\"\nimporters = [\"pkg.*\"]\n",
            &[
                "error: pyproject.toml:4:13: unknown key `import-owners` in [tool.heki]",
                "  = help: `[[tool.heki.import-owners]]` is now `[[tool.heki.import-boundaries]]`: rename the table, its keys are the same",
                &docs("configuration/#import-boundaries"),
            ],
        ),
        // A misspelled key: the nearest key of its table.
        (
            "[tool.heki.lint]\nselct = [\"MUT\"]\n",
            &[
                "error: pyproject.toml:5:1: unknown key `selct` in [tool.heki.lint]",
                "  = help: did you mean `select`?",
                &lint,
            ],
        ),
        // A guessed table: heki has no `contracts` table, its tables are at the top.
        (
            "[[tool.heki.contracts.effect-boundaries]]\nname = \"x\"\n",
            &[
                "error: pyproject.toml:4:13: unknown key `contracts` in [tool.heki]",
                "  = help: heki has no `contracts` table: its keys belong in [tool.heki] itself (`[[tool.heki.effect-boundaries]]`)",
                &docs("configuration/#effect-boundaries"),
            ],
        ),
        // A key like no other: the keys the table has.
        (
            "[tool.heki]\nnope = 1\n",
            &[
                "error: pyproject.toml:5:1: unknown key `nope` in [tool.heki]",
                "  = help: expected one of `baseline`, `cache-dir`, `call-owners`, `call-owners-defaults`, `ecosystem`, `effect-boundaries`, `effect-boundaries-defaults`, `exclude`, `extend-exclude`, `groups`, `import-boundaries`, `import-boundaries-defaults`, `imports`, `include`, `invalidation`, `invalidation-defaults`, `lambda-parameters`, `library-types`, `lint`, `read-owners`, `read-owners-defaults`, `readonly-returns`, `readonly-returns-defaults`, `required-version`, `src`, `target-version`, `walk-mirrors`, `walk-mirrors-defaults`, `write-owners`, `write-owners-defaults`",
                &docs("configuration/#top-level-settings"),
            ],
        ),
        // A value of the wrong type: the type the key takes and a line to copy.
        (
            "[tool.heki.lint]\nselect = \"MUT\"\n",
            &[
                "error: pyproject.toml:5:10: invalid `select` in [tool.heki.lint]: invalid type: string \"MUT\", expected a sequence",
                "  = help: `select` takes an array, for example: `select = [\"EFF\", \"MUT101\"]`",
                &lint,
            ],
        ),
        (
            "[tool.heki]\nlint = 1\n",
            &[
                "  = help: `lint` takes a table, for example: `[tool.heki.lint]`",
                &lint,
            ],
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"s\"\ntargets = \"Model.fields\"\n",
            &[
                "error: pyproject.toml:6:11: invalid `targets` in [[tool.heki.write-owners]]: invalid type: string \"Model.fields\", expected a sequence",
                "  = help: `targets` takes an array, for example: `targets = [\"pkg.model.DataModel.fields\"]`",
                &docs("configuration/#write-owners"),
            ],
        ),
        (
            "[tool.heki]\nsrc = [\"../x\"]\n",
            &[
                "error: pyproject.toml:5:8: invalid `src` entry `../x`: the directory is outside the project root",
                "  = help: list directories relative to the project root: `src = [\"src\"]`",
                &docs("configuration/#module-names-follow-the-source-roots"),
            ],
        ),
        (
            "[tool.heki]\ntarget-version = \"py39\"\n",
            &[
                "error: pyproject.toml:5:18: unknown target version `py39` (expected py311..py315)",
                "  = help: did you mean `py311` or `py312`?",
                &docs("configuration/#the-default-target-version"),
            ],
        ),
        (
            "[tool.heki]\nextend-exclude = [\"gen[erated\"]\n",
            &[
                "error: pyproject.toml:5:19: invalid exclude glob `gen[erated`: error parsing glob 'gen[erated': unclosed character class; missing ']'",
                &docs("configuration/#which-files-are-checked"),
            ],
        ),
        (
            "[tool.heki\n",
            &[
                "error: pyproject.toml:4:11: the configuration file is not valid TOML: unclosed table, expected `]`",
                "  = help: heki reads its settings from this file: fix the TOML here, or name another file with `--config`",
                &docs("configuration/#where-heki-finds-the-configuration"),
            ],
        ),
        // The help shows the header heki reads: a single-bracket header gives an array of
        // tables the wrong type, and a value has no table.
        (
            "[[ecosystem]]\nsymbol = \"m.f\"\n",
            &[
                "error: pyproject.toml:4:3: `ecosystem` at the top level of a `pyproject.toml`",
                "  = help: a `pyproject.toml` holds heki's settings under `[tool.heki]`: move `ecosystem` into `[tool.heki]`, as `[[tool.heki.ecosystem]]`",
                &docs("configuration/#which-tables-hold-the-settings"),
            ],
        ),
        (
            "[[lambda-parameters]]\npassed-to = \"m.register\"\nparameter = \"cb\"\nclasses = [\"m.State\"]\n",
            &[
                "error: pyproject.toml:4:3: `lambda-parameters` at the top level of a `pyproject.toml`",
                "  = help: a `pyproject.toml` holds heki's settings under `[tool.heki]`: move `lambda-parameters` into `[tool.heki]`, as `[[tool.heki.lambda-parameters]]`",
                &docs("configuration/#which-tables-hold-the-settings"),
            ],
        ),
        (
            "[lint]\nselect = [\"EFF\"]\n",
            &[
                "error: pyproject.toml:4:2: `lint` at the top level of a `pyproject.toml`",
                "  = help: a `pyproject.toml` holds heki's settings under `[tool.heki]`: move `lint` into `[tool.heki]`, as `[tool.heki.lint]`",
                &docs("configuration/#which-tables-hold-the-settings"),
            ],
        ),
    ];
    for (i, (config, lines)) in cases.iter().enumerate() {
        let p = project(&format!("cfg_shape_{i}"), config);
        fails_with(&p, &["check"], lines);
    }
    // A value at the top level is written before the first table header.
    let p = Project::new("cfg_shape_top_value");
    p.write("a.py", BLOCKING).write(
        "pyproject.toml",
        "src = [\"src\"]\n\n[project]\nname = \"t\"\n",
    );
    fails_with(
        &p,
        &["check"],
        &[
            "error: pyproject.toml:1:1: `src` at the top level of a `pyproject.toml`",
            "  = help: a `pyproject.toml` holds heki's settings under `[tool.heki]`: move `src` into `[tool.heki]`",
            &docs("configuration/#which-tables-hold-the-settings"),
        ],
    );
    // A `heki.toml` writes its tables without `tool.heki`.
    let p = Project::new("cfg_shape_heki_toml");
    p.write("a.py", BLOCKING)
        .write("heki.toml", "[tool.heki.lint]\nselect = [\"EFF\"]\n");
    fails_with(
        &p,
        &["check"],
        &[
            "error: heki.toml:1:2: `[tool.heki]` outside a `pyproject.toml`",
            "  = help: only a `pyproject.toml` holds the settings under `tool.heki`; this file holds them at the top level: write `[lint]` and `[[write-owners]]`, not `[tool.heki.lint]`",
        ],
    );
    p.write("heki.toml", "select = [\"EFF\"]\n");
    fails_with(
        &p,
        &["check"],
        &[
            "error: heki.toml:1:1: unknown key `select` in the top level",
            "  = help: `select` is a key of [lint]: move it there",
        ],
    );
    // The top level's keys are its tables: the help names the one to move the key to, and
    // lists nothing else.
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(!stderr.contains("takes"), "{stderr}");
    p.write("heki.toml", "[[import-owners]]\nname = \"x\"\n");
    fails_with(
        &p,
        &["check"],
        &[
            "error: heki.toml:1:3: unknown key `import-owners` in the top level",
            "  = help: `[[import-owners]]` is now `[[import-boundaries]]`: rename the table, its keys are the same",
        ],
    );
}

/// A selector that names no rule: the nearest codes or the code of a misspelled rule name,
/// where it is written, and `heki rule --all`.
#[test]
fn unknown_rules_offer_the_nearest_ones() {
    let lint = docs("configuration/#rule-selection-toolhekilint");
    let all = "  = help: `heki rule --all` lists every rule, with its code and name";
    let p = project("rule_shapes", "");
    fails_with(
        &p,
        &["check", "--select", "async-blocking-cal"],
        &[
            "error: unknown rule selector `async-blocking-cal` in `--select`",
            "  = help: did you mean `EFF101` (async-blocking-call)?",
            all,
            &lint,
        ],
    );
    fails_with(
        &p,
        &["check", "--select", "MUT999"],
        &[
            "error: unknown rule selector `MUT999` in `--select`",
            "  = help: did you mean `MUT119` (change-lost-on-new-object)?",
        ],
    );
    // Nothing is close to `NOPE1`: no guess, only the way to list the rules.
    let (code, _, stderr) = p.heki(&["check", "--select", "NOPE1"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("unknown rule selector `NOPE1` in `--select`"),
        "{stderr}"
    );
    assert!(!stderr.contains("did you mean"), "{stderr}");
    assert!(stderr.contains(all), "{stderr}");
    for (config, lines) in [
        (
            "[tool.heki.lint]\nignore = [\"EFF1O1\"]\n",
            [
                "error: pyproject.toml:5:11: unknown rule selector `EFF1O1` in `lint.ignore`",
                "  = help: did you mean `EFF101` (async-blocking-call)?",
            ],
        ),
        (
            "[tool.heki.lint.per-file-ignores]\n\"tests/**\" = [\"EFFF\"]\n",
            [
                "error: pyproject.toml:5:15: unknown rule selector `EFFF` in `lint.per-file-ignores`",
                "  = help: did you mean `EFF`?",
            ],
        ),
        (
            "[tool.heki.lint.severity]\nEFF1011 = \"error\"\n",
            [
                "error: pyproject.toml:5:1: unknown rule selector `EFF1011` in `lint.severity`",
                "  = help: did you mean `EFF101` (async-blocking-call)?",
            ],
        ),
        (
            "[tool.heki.lint.per-file-ignores]\n\"a[.py\" = [\"EFF\"]\n",
            [
                "error: pyproject.toml:5:1: invalid glob `a[.py` in `lint.per-file-ignores`: error parsing glob 'a[.py': unclosed character class; missing ']'",
                "  = help: a key of `per-file-ignores` is a glob of project-relative paths, as `\"tests/**\"`",
            ],
        ),
    ] {
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\n\n{config}"),
        );
        fails_with(&p, &["check"], &[lines[0], lines[1], &lint]);
    }
    let rules = docs("rules/");
    fails_with(
        &p,
        &["rule", "async-blockng-call"],
        &[
            "error: unknown rule `async-blockng-call`",
            "  = help: did you mean `EFF101` (async-blocking-call)?",
            "  = help: a rule is named by its code (`EFF101`) or its name (`async-blocking-call`)",
            all,
            &rules,
        ],
    );
    let (code, stdout, _) = p.heki(&["rule", "NOPE1", "--output-format", "json"]);
    assert_eq!(code, 2);
    let error: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(error["error"]["message"], "unknown rule `NOPE1`");
    assert_eq!(error["error"]["docs"], format!("{SITE}rules/"));
}

/// A code or a name of a rule heki removed is an unknown rule whose help says what became of
/// it, the rule to write now or what reports it, instead of offering the nearest rule.
#[test]
fn removed_rules_say_what_became_of_them() {
    let all = "  = help: `heki rule --all` lists every rule, with its code and name";
    let imp301 = "  = help: `IMP301` (development-dependency-at-import-time) was removed: ty's \
        `missing-direct-dependency` reports imports of distributions declared only in a dependency \
        group";
    let eff113 = "  = help: `EFF113` (loop-possible-db-query) is now the heuristic tier of `EFF103` \
        (loop-db-query): write `EFF103`";
    let p = project("removed_rules", "");
    for (selector, help) in [
        ("IMP301", imp301),
        ("development-dependency-at-import-time", imp301),
        (
            "EFF111",
            "  = help: `EFF111` (async-possibly-blocking-call) is now the heuristic tier of \
            `EFF101` (async-blocking-call): write `EFF101`",
        ),
        ("loop-possible-db-query", eff113),
        (
            "mut109",
            "  = help: `MUT109` is now `MUT208` (write-without-invalidation): write `MUT208`",
        ),
    ] {
        let error = format!("error: unknown rule selector `{selector}` in `--select`");
        fails_with(&p, &["check", "--select", selector], &[&error, help, all]);
        let (_, _, stderr) = p.heki(&["check", "--select", selector]);
        assert!(!stderr.contains("did you mean"), "{stderr}");
    }
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [\"EFF113\"]\n",
    );
    fails_with(
        &p,
        &["check"],
        &[
            "error: pyproject.toml:5:11: unknown rule selector `EFF113` in `lint.ignore`",
            eff113,
        ],
    );
    fails_with(
        &p,
        &["rule", "IMP301"],
        &["error: unknown rule `IMP301`", imp301],
    );
    // The rule that has the reports now is the candidate a tool reading the JSON error takes.
    for (rule, candidates) in [("EFF111", vec!["EFF101"]), ("IMP301", vec![])] {
        let (code, stdout, _) = p.heki(&["rule", rule, "--output-format", "json"]);
        assert_eq!(code, 2);
        let error: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(
            error["error"]["candidates"],
            Value::from(candidates),
            "{rule}"
        );
    }
}

/// The contracts' and the ecosystem entries' mistakes, at the value in the file.
#[test]
fn contract_errors_point_at_the_value() {
    let boundary = "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"*.render\"]\n";
    let cases: Vec<(String, Vec<&str>, &str)> = vec![
        (
            format!("{boundary}forbid = [\"blockng\"]\n"),
            vec![
                "error: pyproject.toml:7:11: unknown `forbid` token `blockng` in effect-boundaries `b`",
                "  = help: did you mean `blocking` or `blocking-db`?",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}forbid = [\"writes-targets\"]\n"),
            vec![
                "error: pyproject.toml:7:11: unknown `forbid` token `writes-targets` in effect-boundaries `b`",
                "  = help: `writes-targets` is removed: `forbid-writes` forbids what it lists by itself",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}forbid = [\"reads-targets\"]\n"),
            vec![
                "error: pyproject.toml:7:11: unknown `forbid` token `reads-targets` in effect-boundaries `b`",
                "  = help: `reads-targets` is removed: `forbid-reads` forbids what it lists by itself",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}forbid = [\"calls\"]\n"),
            vec![
                "error: pyproject.toml:7:11: unknown `forbid` token `calls` in effect-boundaries `b`",
                "  = help: `calls` is removed: `forbid-calls` forbids what it lists by itself",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}forbid = [\"reads-environment\", \"writes-environment\"]\n"),
            vec![
                "error: pyproject.toml:7:32: unknown `forbid` token `writes-environment` in effect-boundaries `b`",
                "  = help: `writes-environment` is now `writes-environment-variables`: rename the token, it forbids the same changes",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}forbid = [\"import-probe\"]\n"),
            vec![
                "error: pyproject.toml:7:11: unknown `forbid` token `import-probe` in effect-boundaries `b`",
                "  = help: did you mean `import-probes`?",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}allow-writes = [\"M.a\"]\n"),
            vec![
                "error: pyproject.toml:7:1: effect-boundaries `b` sets `allow-writes` but no `forbid-writes`",
                "  = help: add `forbid-writes`, the attributes whose writes the boundary forbids, of which `allow-writes` lists the ones it allows",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            format!("{boundary}allow-reads = [\"M.a\"]\n"),
            vec![
                "error: pyproject.toml:7:1: effect-boundaries `b` sets `allow-reads` but no `forbid-reads`",
                "  = help: add `forbid-reads`, the attributes whose reads the boundary forbids, of which `allow-reads` lists the ones it allows",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"fields\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:6:12: invalid write-owners target `fields` (expected `Class.attr`)",
                "  = help: write a target as a class and its attribute: `\"pkg.model.DataModel.fields\"`, `\"DataModel.*\"`",
            ],
            "configuration/#write-owners",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"M.f\"]\nunresolved = \"reprot\"\n".to_owned(),
            vec![
                "error: pyproject.toml:7:14: unknown `unresolved` value `reprot` in write-owners `s` (expected `unique`, `ignore`, or `report`)",
                "  = help: did you mean `report`?",
            ],
            "configuration/#write-owners",
        ),
        (
            "[[tool.heki.call-owners]]\nname = \"c\"\ntargets = [\"M.f\"]\nreferences = \"reads\"\n".to_owned(),
            vec![
                "error: pyproject.toml:7:14: `references` value `reads` in call-owners `c` is renamed",
                "  = help: `\"reads\"` is now `\"all\"`, which counts the same uses",
            ],
            "configuration/#call-owners",
        ),
        (
            format!("{boundary}forbid-calls = [\"M.f\"]\nreferences = \"reads\"\n"),
            vec![
                "error: pyproject.toml:8:14: `references` value `reads` in effect-boundaries `b` is renamed",
                "  = help: `\"reads\"` is now `\"all\"`, which counts the same uses",
            ],
            "configuration/#effect-boundaries",
        ),
        // A contract without a name is found among the tables without one.
        (
            "[[tool.heki.call-owners]]\nname = \"c\"\ntargets = [\"M.g\"]\n\n[[tool.heki.call-owners]]\ntargets = [\"M.f\"]\nreferences = \"reads\"\n".to_owned(),
            vec![
                "error: pyproject.toml:10:14: `references` value `reads` in call-owners `M.f` is renamed",
                "  = help: `\"reads\"` is now `\"all\"`, which counts the same uses",
            ],
            "configuration/#call-owners",
        ),
        (
            "[[tool.heki.effect-boundaries]]\nscopes = [\"*.render\"]\nforbid = [\"slep\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:6:11: unknown `forbid` token `slep` in effect-boundaries `*.render`",
            ],
            "configuration/#effect-boundaries",
        ),
        // A value of a group is said at the group's entry, for a contract with or without a name,
        // and not at another table that writes the same value.
        (
            "[tool.heki.groups]\ntokens = [\"slep\"]\n\n[[tool.heki.effect-boundaries]]\nscopes = [\"*.render\"]\nforbid = [\"@tokens\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:5:11: unknown `forbid` token `slep` in effect-boundaries `*.render`",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            "[tool.heki.groups]\ntokens = [\"slep\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"*.render\"]\nforbid = [\"@tokens\"]\n\n[[tool.heki.effect-boundaries]]\nscopes = [\"*.view\"]\nforbid = [\"slep\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:5:11: unknown `forbid` token `slep` in effect-boundaries `b`",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"M.f\"]\nallowed-writers = [\"Store.[*\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:7:20: invalid glob `Store.[*` in write-owners.allowed-writers: error parsing glob 'Store.[*': unclosed character class; missing ']'",
                "  = help: a pattern is a dotted name with `*`, `?`, or `[...]`: `\"pkg.parser.*\"`, `\"*.render\"`",
            ],
            "configuration/#write-owners",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"M.f\"]\nallowed-writers = [\n  { modules = [\"Store.[*\"] }\n]\n".to_owned(),
            vec![
                "error: pyproject.toml:8:16: invalid glob `Store.[*` in write-owners.allowed-writers: error parsing glob 'Store.[*': unclosed character class; missing ']'",
                "  = help: a pattern is a dotted name with `*`, `?`, or `[...]`: `\"pkg.parser.*\"`, `\"*.render\"`",
            ],
            "configuration/#write-owners",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"M.f\"]\nallowed-writers = [\"a:b:c\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:7:20: invalid pattern `a:b:c` in write-owners.allowed-writers (expected `module:qualname`, one colon with a name on each side)",
                "  = help: write a dotted name: `\"pkg.db.Session.commit\"`, `\"pkg.api.LIMIT\"`",
            ],
            "configuration/#write-owners",
        ),
        (
            "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = ['M.attr[\"k\"]']\n".to_owned(),
            vec![
                "error: pyproject.toml:6:12: invalid read-owners target `M.attr[\"k\"]`: a container entry (`Class.attr[\"key\"]`) or the items of a class (`Class[*]`) is a write target only; reads are of `Class.attr`",
                "  = help: a read target is `Class.attr`: drop the `[\"key\"]`, or make the entry a `write-owners` target",
            ],
            "configuration/#read-owners",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\neffects = [\"blocking_nett\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:6:12: invalid effect kind `blocking_nett` in user ecosystem override",
                "  = help: did you mean `blocking_net` or `blocking_sync`?",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ncopy-sanitizer = \"deap\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:18: invalid copy-sanitizer `deap` in user ecosystem override (`shallow` or `deep`)",
                "  = help: did you mean `deep`?",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\none-at-a-time = \"nope\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:17: invalid one-at-a-time `nope` in user ecosystem override (`always`, `when_unbound`, or `unbinds`)",
                "  = help: expected one of `always`, `when_unbound`, `unbinds`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ntask-scope = \"yes\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:14: invalid `task-scope` in [[tool.heki.ecosystem]]: invalid type: string \"yes\", expected a boolean",
                "  = help: `task-scope` takes `true` or `false`, for example: `task-scope = true`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\nwraps-generator = 0\n".to_owned(),
            vec![
                "error: pyproject.toml:6:19: invalid `wraps-generator` in [[tool.heki.ecosystem]]: invalid type: integer `0`, expected struct ArgSlotSetting",
                "  = help: `wraps-generator` takes a table, for example: `wraps-generator = { arg = 0, param = \"dependency\" }`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\nwraps-generator = { arg = \"x\" }\n".to_owned(),
            vec![
                "error: pyproject.toml:6:27: invalid `arg` in [tool.heki.ecosystem.wraps-generator]: invalid type: string \"x\", expected u8",
                "  = help: `arg` takes an integer, for example: `arg = 0`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ncontext-token = \"yes\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:17: invalid `context-token` in [[tool.heki.ecosystem]]: invalid type: string \"yes\", expected `true`, `false`, or a table with `reset`",
                "  = help: `context-token` takes `true`, `false`, or a table naming the reset (`{ reset = \"opentelemetry.context.detach\" }`), for example: `context-token = true`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ncontext-token = { reset = \"m.detach()\" }\n".to_owned(),
            vec![
                "error: pyproject.toml:6:27: invalid context-token reset `m.detach()` in user ecosystem override (a method name or a dotted function path)",
                "  = help: name the method of the same receiver that takes the token (`reset = \"reset\"`), or the function by its module (`reset = \"opentelemetry.context.detach\"`)",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ncontext-token = { rest = \"reset\" }\n".to_owned(),
            vec![
                "error: pyproject.toml:6:19: invalid `context-token` in [[tool.heki.ecosystem]]: unknown field `rest`, expected `reset`",
                "  = help: `context-token` takes `true`, `false`, or a table naming the reset (`{ reset = \"opentelemetry.context.detach\" }`), for example: `context-token = true`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ndata-value = \"xml\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:14: invalid data-value `xml` in user ecosystem override (`\"json\"` or `false`)",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ndata-value = true\n".to_owned(),
            vec![
                "error: pyproject.toml:6:1: invalid data-value `true` in user ecosystem override (`\"json\"` or `false`)",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ndata-value = 1\n".to_owned(),
            vec![
                "error: pyproject.toml:6:14: invalid `data-value` in [[tool.heki.ecosystem]]: invalid type: integer `1`, expected a kind of data value (`\"json\"`) or `false`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\nnondeterminism = \"time\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:18: invalid nondeterminism `time` in user ecosystem override (`\"clock\"`, `\"random\"`, or `false`)",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\nnondeterminism = true\n".to_owned(),
            vec![
                "error: pyproject.toml:6:1: invalid nondeterminism `true` in user ecosystem override (`\"clock\"`, `\"random\"`, or `false`)",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\nnondeterminism = 1\n".to_owned(),
            vec![
                "error: pyproject.toml:6:18: invalid `nondeterminism` in [[tool.heki.ecosystem]]: invalid type: integer `1`, expected `\"clock\"`, `\"random\"`, or `false`",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\ndata-key = \"yes\"\n".to_owned(),
            vec![
                "error: pyproject.toml:6:12: invalid `data-key` in [[tool.heki.ecosystem]]: invalid type: string \"yes\", expected a boolean",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.f\"\nwraps-generator = { args = 0 }\n".to_owned(),
            vec![
                "error: pyproject.toml:6:21: unknown key `args` in [tool.heki.ecosystem.wraps-generator]",
                "  = help: did you mean `arg`?",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        (
            "[[tool.heki.ecosystem]]\nsymbol = \"m.C.client\"\nattribute-type = \"m.Chat\"\neffects = [\"blocking_net\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:5:10: `attribute-type` in the user ecosystem override of `m.C.client` takes no other key: it describes reading an attribute, not calling it",
                "  = help: describe reading the attribute and calling what it gives in two entries: one with `attribute-type`, one with the call's keys for the class it names",
            ],
            "configuration/#ecosystem-knowledge-toolhekiecosystem",
        ),
        // The `exclude` of a boundary takes the entries of a list of functions, its tables the
        // keys of a function table.
        (
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"pkg.*\"]\nexclude = [{ module = [\"pkg.config\"] }]\nforbid = [\"blocking\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:7:12: invalid `exclude` in [[tool.heki.effect-boundaries]]: unknown key `module` in a function table (did you mean `modules`?), which takes `modules`, `names`, `subclasses-of`, `decorated-with`, `methods`, `exclude`",
                "  = help: `exclude` takes an array, for example: `exclude = [\"pkg.settings\"]`",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [{ module = [\"pkg.*\"] }]\nforbid = [\"blocking\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:6:11: invalid `scopes` in [[tool.heki.effect-boundaries]]: unknown key `module` in a function table (did you mean `modules`?), which takes `modules`, `names`, `subclasses-of`, `decorated-with`, `methods`, `exclude`",
                "  = help: `scopes` takes an array, for example: `scopes = [\"pkg.api\", { modules = [\"pkg.*\"], exclude = [\"pkg.settings\"] }]`",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [{ modules = [\"pkg.*\"], excludes = [\"pkg.config\"] }]\nforbid = [\"blocking\"]\n".to_owned(),
            vec![
                "error: pyproject.toml:6:11: invalid `scopes` in [[tool.heki.effect-boundaries]]: unknown key `excludes` in a function table (did you mean `exclude`?), which takes `modules`, `names`, `subclasses-of`, `decorated-with`, `methods`, `exclude`",
            ],
            "configuration/#effect-boundaries",
        ),
    ];
    for (i, (config, mut lines, anchor)) in cases.into_iter().enumerate() {
        let p = project(&format!("contract_shape_{i}"), &config);
        let section = docs(anchor);
        lines.push(&section);
        fails_with(&p, &["check"], &lines);
    }
}

/// A key that takes one of a few words, and an entry in a removed form, is an error wherever the
/// configuration writes it: in a contract of a rule the run does not select, and in a defaults
/// table whose key every contract sets itself, of the main file or an included one. A value a
/// contract takes from its defaults table is said in the contract, at the defaults table.
#[test]
fn every_contract_and_defaults_table_is_checked_whatever_rules_run() {
    let every_rule: &[&str] = &["check"];
    let deselected: &[&str] = &["check", "--select", "OPT101"];
    let include = "[tool.heki]\ninclude = [\"contracts.toml\"]\n";
    // The main file's text, an included file's, the arguments, the lines, and the docs anchor.
    type Row<'a> = (
        String,
        Option<&'a str>,
        &'a [&'a str],
        Vec<&'a str>,
        &'a str,
    );
    let cases: Vec<Row> = vec![
        (
            "[tool.heki.call-owners-defaults]\nreferences = \"bogus\"\n\n[[tool.heki.call-owners]]\ntargets = [\"a.handler\"]\nreferences = \"calls\"\n".to_owned(),
            None,
            every_rule,
            vec![
                "error: pyproject.toml:5:14: unknown `references` value `bogus` in call-owners-defaults (expected `ignore`, `calls`, `calls-and-bases`, or `all`)",
            ],
            "configuration/#call-owners",
        ),
        (
            "[[tool.heki.call-owners]]\ntargets = [\"a.handler\"]\nreferences = \"bogus\"\n".to_owned(),
            None,
            deselected,
            vec![
                "error: pyproject.toml:6:14: unknown `references` value `bogus` in call-owners `a.handler` (expected `ignore`, `calls`, `calls-and-bases`, or `all`)",
            ],
            "configuration/#call-owners",
        ),
        (
            "[tool.heki.call-owners-defaults]\nallowed-callers = [\"a:handler\"]\n\n[[tool.heki.call-owners]]\ntargets = [\"a.handler\"]\nallowed-callers = [\"a.handler\"]\n".to_owned(),
            None,
            every_rule,
            vec![
                "error: pyproject.toml:5:1: 1 configuration entry is written in a form heki no longer reads",
                "  = help: `module:name` is written `module.name` (1): pyproject.toml:5 `a:handler` -> `a.handler`",
            ],
            "contracts/migrating/#removed-forms-and-keys",
        ),
        // Every contract sets the key over the default.
        (
            "[tool.heki.write-owners-defaults]\nunresolved = \"reprot\"\n\n[[tool.heki.write-owners]]\ntargets = [\"a.C.x\"]\nunresolved = \"report\"\n\n[[tool.heki.write-owners]]\ntargets = [\"a.C.y\"]\nunresolved = \"ignore\"\n".to_owned(),
            None,
            every_rule,
            vec![
                "error: pyproject.toml:5:14: unknown `unresolved` value `reprot` in write-owners-defaults (expected `unique`, `ignore`, or `report`)",
                "  = help: did you mean `report`?",
            ],
            "configuration/#write-owners",
        ),
        (
            "[[tool.heki.import-boundaries]]\nimporters = [\"a\"]\nforbid-imports = [\"os\"]\nreach = \"far\"\n".to_owned(),
            None,
            &["check", "--select", "MUT201"],
            vec![
                "error: pyproject.toml:7:9: unknown `reach` value `far` in import-boundaries `a` (expected `statement`, `import-time`, or `all`)",
            ],
            "configuration/#import-boundaries",
        ),
        // A contract that takes the value from its defaults table.
        (
            "[tool.heki.write-owners-defaults]\nfresh-objects = \"maybe\"\n\n[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"a.C.x\"]\n".to_owned(),
            None,
            deselected,
            vec![
                "error: pyproject.toml:5:17: unknown `fresh-objects` value `maybe` in write-owners `s` (expected `allow` or `report`)",
            ],
            "configuration/#write-owners",
        ),
        // An included file: its contracts and its defaults table, at its own lines.
        (
            include.to_owned(),
            Some("[call-owners-defaults]\nreferences = \"calls\"\n\n[[call-owners]]\nname = \"c\"\ntargets = [\"a.handler\"]\nattribution = \"lexicl\"\n"),
            deselected,
            vec![
                "error: contracts.toml:7:15: unknown `attribution` value `lexicl` in call-owners `c` (expected `call-graph` or `lexical`)",
                "  = help: did you mean `lexical`?",
            ],
            "configuration/#call-owners",
        ),
        (
            include.to_owned(),
            Some("[call-owners-defaults]\nown-receiver = \"alow\"\n\n[[call-owners]]\ntargets = [\"a.handler\"]\nown-receiver = \"allow\"\n"),
            every_rule,
            vec![
                "error: contracts.toml:2:16: unknown `own-receiver` value `alow` in call-owners-defaults (expected `report` or `allow`)",
                "  = help: did you mean `allow`?",
            ],
            "configuration/#call-owners",
        ),
        // A removed spelling, in a contract of a rule the run does not select and in a defaults
        // table every contract sets the key over.
        (
            "[[tool.heki.call-owners]]\ntargets = [\"a.handler\"]\nreferences = \"reads\"\n".to_owned(),
            None,
            deselected,
            vec![
                "error: pyproject.toml:6:14: `references` value `reads` in call-owners `a.handler` is renamed",
                "  = help: `\"reads\"` is now `\"all\"`, which counts the same uses",
            ],
            "configuration/#call-owners",
        ),
        (
            "[tool.heki.effect-boundaries-defaults]\nreferences = \"reads\"\n\n[[tool.heki.effect-boundaries]]\nscopes = [\"a\"]\nforbid-calls = [\"a.handler\"]\nreferences = \"calls\"\n".to_owned(),
            None,
            every_rule,
            vec![
                "error: pyproject.toml:5:14: `references` value `reads` in effect-boundaries-defaults is renamed",
                "  = help: `\"reads\"` is now `\"all\"`, which counts the same uses",
            ],
            "configuration/#effect-boundaries",
        ),
        (
            "[tool.heki.effect-boundaries-defaults]\nforbid-writes = [\"a.*:REGISTRY\"]\n\n[[tool.heki.effect-boundaries]]\nscopes = [\"a\"]\nforbid-writes = [\"a.REGISTRY\"]\n".to_owned(),
            None,
            deselected,
            vec![
                "error: pyproject.toml:5:1: 1 configuration entry is written in a form heki no longer reads",
                "  = help: a name in the namespaces of the modules a glob names, as in `pkg.*:NAME` in a key that names attributes, is written `{ modules = [\"pkg.*\"], names = [\"NAME\"] }`, with the same glob and name (1): pyproject.toml:5 `a.*:REGISTRY` -> `{ modules = [\"a.*\"], names = [\"REGISTRY\"] }`",
            ],
            "contracts/migrating/#removed-forms-and-keys",
        ),
    ];
    for (i, (config, included, args, mut lines, anchor)) in cases.into_iter().enumerate() {
        let p = project(&format!("every_table_{i}"), &config);
        if let Some(included) = included {
            p.write("contracts.toml", included);
        }
        let section = docs(anchor);
        lines.push(&section);
        fails_with(&p, args, &lines);
    }
    // The same tables with words the keys take are no error, whatever rules run.
    let p = project(
        "every_table_correct",
        "[tool.heki]\ninclude = [\"contracts.toml\"]\n\n[tool.heki.call-owners-defaults]\nreferences = \"all\"\nunresolved = \"unique\"\n\n[[tool.heki.call-owners]]\ntargets = [\"a.handler\"]\nreferences = \"calls\"\nattribution = \"lexical\"\n\n[[tool.heki.import-boundaries]]\nimporters = [\"a\"]\nforbid-imports = [\"os\"]\nreach = \"import-time\"\n",
    );
    p.write(
        "contracts.toml",
        "[effect-boundaries-defaults]\nfresh-objects = \"report\"\n\n[[effect-boundaries]]\nscopes = [\"a\"]\nforbid = [\"sleep\"]\nfresh-objects = \"allow\"\nunresolved = \"report\"\n",
    );
    for args in [every_rule, deselected] {
        let (code, stdout, stderr) = p.heki(args);
        assert_ne!(code, 2, "{args:?}: {stdout}{stderr}");
        assert!(
            !stderr.lines().any(|line| line.starts_with("error")),
            "{args:?}: {stderr}"
        );
    }
}

/// The effect-boundary keys the `forbid-*` lists replaced, and `allowed-callees`, now
/// `allow-calls`, are unknown keys whose help says what to write. A `*-targets` list forbade
/// what it listed only with its `forbid` token, so its help moves it on that condition. A near
/// miss of a key gets the nearest keys.
#[test]
fn removed_and_near_miss_boundary_keys_say_what_to_write() {
    let writes = "list the attributes whose writes the boundary forbids in `forbid-writes`, and keep the exceptions in `allow-writes`";
    let reads = "list the attributes whose reads the boundary forbids in `forbid-reads`, and keep the exceptions in `allow-reads`";
    let targets = |key: &str, token: &str, list: &str| {
        format!(
            "  = help: `{key}` is removed: with `\"{token}\"` in `forbid`, move its entries to `{list}`, and without that token, where the list forbade nothing, drop the key"
        )
    };
    let callees = "  = help: `allowed-callees` is now `allow-calls`: rename the key and keep what its entries name, in the forms heki reads now (`module:name` is written `module.name`)";
    let probes = "  = help: `import-probes` is removed: for `\"report\"`, add `\"import-probes\"` to `forbid`, and for `\"allow\"`, the default, drop the key";
    let cases: Vec<(&str, String)> = vec![
        (
            "write-targets = [\"M.a\"]",
            targets("write-targets", "writes-targets", "forbid-writes"),
        ),
        (
            "write-universe = [\"M.a\"]",
            format!("  = help: `write-universe` is removed: {writes}"),
        ),
        (
            "read-targets = [\"M.a\"]",
            targets("read-targets", "reads-targets", "forbid-reads"),
        ),
        (
            "read-universe = [\"M.a\"]",
            format!("  = help: `read-universe` is removed: {reads}"),
        ),
        (
            "call-targets = [\"m.f\"]",
            targets("call-targets", "calls", "forbid-calls"),
        ),
        ("import-probes = \"report\"", probes.to_owned()),
        ("import-probes = \"allow\"", probes.to_owned()),
        ("allowed-callees = [\"m.f\"]", callees.to_owned()),
        (
            "allowed-calls = [\"m.f\"]",
            "  = help: did you mean `allow-calls` or `allow-reads`?".to_owned(),
        ),
        (
            "allow-callees = [\"m.f\"]",
            "  = help: did you mean `allow-calls` or `allow-reads`?".to_owned(),
        ),
        (
            "forbid-write = [\"M.a\"]",
            "  = help: did you mean `forbid-writes` or `forbid`?".to_owned(),
        ),
        (
            "forbidden-writes = [\"M.a\"]",
            "  = help: did you mean `forbid-writes` or `forbid-reads`?".to_owned(),
        ),
        (
            "forbid-read = [\"M.a\"]",
            "  = help: did you mean `forbid-reads` or `forbid`?".to_owned(),
        ),
        (
            "forbid-call = [\"m.f\"]",
            "  = help: did you mean `forbid-calls` or `forbid`?".to_owned(),
        ),
    ];
    let section = docs("configuration/#effect-boundaries");
    for (i, (line, help)) in cases.iter().enumerate() {
        let key = line.split_once(' ').unwrap().0;
        let p = project(
            &format!("boundary_key_{i}"),
            &format!(
                "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"*.render\"]\n{line}\n"
            ),
        );
        let error = format!(
            "error: pyproject.toml:7:1: unknown key `{key}` in [[tool.heki.effect-boundaries]]"
        );
        fails_with(&p, &["check"], &[&error, help, &section]);
    }
    // The defaults table of the kind reads the same help.
    for (i, (line, help)) in [
        (
            "write-universe = [\"M.*\"]",
            format!("  = help: `write-universe` is removed: {writes}"),
        ),
        ("allowed-callees = [\"m.f\"]", callees.to_owned()),
    ]
    .iter()
    .enumerate()
    {
        let key = line.split_once(' ').unwrap().0;
        let p = project(
            &format!("boundary_key_defaults_{i}"),
            &format!("[tool.heki.effect-boundaries-defaults]\n{line}\n"),
        );
        let error = format!(
            "error: pyproject.toml:5:1: unknown key `{key}` in [tool.heki.effect-boundaries-defaults]"
        );
        fails_with(&p, &["check"], &[&error, help, &section]);
    }
}

/// The contract keys removed with no new spelling are errors at their line whose help says
/// what to write instead: in a contract table, a defaults table, `[lint]`, the top level, a
/// selector table, an import pair of `exclude`, and a group written into `exclude`. The keys
/// renamed or merged into another are errors whose help names the key to write.
#[test]
fn removed_contract_keys_say_what_to_write() {
    let rows = "check the rows of the code's table in a project test over `heki inspect --project`";
    let cases: Vec<(&str, &str, String, String, &str)> = vec![
        (
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.M.a\"]\nallowance-reasons = \"required\"\n",
            "error: pyproject.toml:7:1: unknown key `allowance-reasons` in [[tool.heki.write-owners]]",
            "  = help: `allowance-reasons` is removed: a group's `reason` (`name = { reason = \"...\", entries = [...] }`) is still shown with the reports of its entries, and a project test over the configuration can require one for each allowance".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.effect-boundaries]]\nname = \"b\"\nscopes = [\"*.render\"]\nexempt-decorators = [{ name = \"pkg.quiet\" }]\n",
            "error: pyproject.toml:7:1: unknown key `exempt-decorators` in [[tool.heki.effect-boundaries]]",
            "  = help: `exempt-decorators` is removed: list the exempted functions in an allowing key of the contract, or suppress a report on its line with `# heki: ignore[CODE]`, which `--report-suppressed` lists".to_owned(),
            docs("configuration/#effect-boundaries"),
            "",
        ),
        (
            "[tool.heki.write-owners-defaults]\ninclude-overrides = true\n",
            "error: pyproject.toml:5:1: unknown key `include-overrides` in [tool.heki.write-owners-defaults]",
            "  = help: `include-overrides` is removed: a function table names a method and its overrides, `{ subclasses-of = [\"pkg.Base\"], methods = \"run\" }`".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg\"]\nsource = \"gen/c.py:3\"\n",
            "error: pyproject.toml:7:1: unknown key `source` in [[tool.heki.import-boundaries]]",
            "  = help: `source` is removed: write the contract in the configuration, where its reports point".to_owned(),
            docs("configuration/#import-boundaries"),
            "",
        ),
        (
            "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"pkg.M.a\"]\nentry-sources = { \"pkg.M.a\" = \"gen/c.py:3\" }\n",
            "error: pyproject.toml:7:1: unknown key `entry-sources` in [[tool.heki.read-owners]]",
            "  = help: `entry-sources` is removed: write the entries in the configuration, where their reports point".to_owned(),
            docs("configuration/#read-owners"),
            "",
        ),
        (
            "[tool.heki.lint]\ninherited-contract-entries = true\n",
            "error: pyproject.toml:5:1: unknown key `inherited-contract-entries` in [tool.heki.lint]",
            "  = help: `inherited-contract-entries` is removed: a project test over the configuration can require that a `Class.attr` entry names the class that declares `attr`".to_owned(),
            docs("configuration/#rule-selection-toolhekilint"),
            "",
        ),
        (
            "[tool.heki.sources.facts]\ntable = \"pkg.FACTS\"\nfields = [\"name\"]\n",
            "error: pyproject.toml:4:12: unknown key `sources` in [tool.heki]",
            format!("  = help: `[sources]` is removed: list the entries in the contract, or {rows}"),
            docs("configuration/#top-level-settings"),
            "",
        ),
        // An included file holds no `[sources]` either.
        (
            "[tool.heki]\ninclude = [\"c.toml\"]\n",
            "error: c.toml:1:2: unknown key `sources` in the top level",
            format!("  = help: `[sources]` is removed: list the entries in the contract, or {rows}"),
            docs("configuration/#top-level-settings"),
            "[sources.facts]\ntable = \"pkg.FACTS\"\nfields = [\"name\"]\n",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.M.a\"]\nallowed-writers = [{ source = \"facts\", methods = \"x\" }]\n",
            "error: pyproject.toml:7:20: invalid `allowed-writers` in [[tool.heki.write-owners]]: `source` is removed with `[sources]`: list the entries the rows named, or check the rows of the code's table in a project test over `heki inspect --project`",
            "  = help: `allowed-writers` takes an array".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.M.a\"]\nallowed-writers = [{ modules = [\"pkg\"], where = { kind = [\"a\"] } }]\n",
            "error: pyproject.toml:7:20: invalid `allowed-writers` in [[tool.heki.write-owners]]: `where` is removed with `[sources]`: list the entries the rows named, or check the rows of the code's table in a project test over `heki inspect --project`",
            "  = help: `allowed-writers` takes an array".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.M.a\"]\nallowed-writers = [{ subclasses-of = [\"pkg.M\"], methods = { field = \"member\" } }]\n",
            "error: pyproject.toml:7:20: invalid `allowed-writers` in [[tool.heki.write-owners]]: `methods = { field = ... }` is removed with `[sources]`: write the names in the table, or check the rows of the code's table in a project test over `heki inspect --project`",
            "  = help: `allowed-writers` takes an array".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.M.a\"]\nallowed-writers = [{ classes = \"pkg.M\", methods = \"run\" }]\n",
            "error: pyproject.toml:7:20: invalid `allowed-writers` in [[tool.heki.write-owners]]: `classes` is removed from function tables: name the classes by their full dotted name in `subclasses-of`, `{ subclasses-of = [\"pkg.Base\"], methods = \"run\" }`, which takes in their subclasses, by their decorators in `decorated-with`, `{ decorated-with = [\"pkg.registry.register\"], methods = \"run\" }`, or name the methods by their qualname in `names`, `{ names = [\"*Host.run\"] }`",
            "  = help: `allowed-writers` takes an array".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [{ classes = { field = \"owner\" }, attributes = \"_x\" }]\n",
            "error: pyproject.toml:6:12: invalid `targets` in [[tool.heki.write-owners]]: `classes = { field = ... }` is removed with `[sources]`: write the names in the table, or check the rows of the code's table in a project test over `heki inspect --project`",
            "  = help: `targets` takes an array".to_owned(),
            docs("configuration/#write-owners"),
            "",
        ),
        (
            "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [{ classes = \"pkg.M\", attributes = \"_cache\", key = { attr = \"pkg.keys.KEY\" } }]\n",
            "error: pyproject.toml:6:12: invalid `targets` in [[tool.heki.read-owners]]: `key = { attr = ... }` is removed: write the text of the constant, `key = \"...\"`, and `unmatched-contract-entries` names an entry that matches nothing",
            "  = help: `targets` takes an array".to_owned(),
            docs("configuration/#read-owners"),
            "",
        ),
        (
            "[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.cli\"]\nexclude = [\"pkg.cli -> pkg.db\"]\n",
            "error: pyproject.toml:7:12: invalid `exclude` in [[tool.heki.import-boundaries]]: the arrow shorthand `pkg.cli -> pkg.db` is removed",
            "  = help: `exclude` takes an array".to_owned(),
            docs("configuration/#import-boundaries"),
            "",
        ),
        // A group's arrow is said at the group's entry.
        (
            "[tool.heki.groups]\npairs = [\"pkg.cli -> pkg.db\"]\n\n[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.cli\"]\nexclude = [\"@pairs\"]\n",
            "error: pyproject.toml:5:10: invalid `exclude` in [[tool.heki.import-boundaries]]: the arrow shorthand `pkg.cli -> pkg.db` is removed: write the pair as a table, `{ importer = \"pkg.cli\", imported = \"pkg.db\" }`",
            "  = help: `exclude` takes an array".to_owned(),
            docs("configuration/#import-boundaries"),
            "",
        ),
        (
            "[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.*\"]\nexempt-importers = [\"pkg.cli\"]\n",
            "error: pyproject.toml:7:1: unknown key `exempt-importers` in [[tool.heki.import-boundaries]]",
            "  = help: `exempt-importers` is now `exclude`: rename the key, its module patterns are the same".to_owned(),
            docs("configuration/#import-boundaries"),
            "",
        ),
        (
            "[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.*\"]\nignored-imports = [{ importer = \"pkg.cli\", imported = \"pkg.db\" }]\n",
            "error: pyproject.toml:7:1: unknown key `ignored-imports` in [[tool.heki.import-boundaries]]",
            "  = help: `ignored-imports` is now `exclude`: move its import pair tables into `exclude`, beside the module patterns of the importers it leaves out".to_owned(),
            docs("configuration/#import-boundaries"),
            "",
        ),
        (
            "[tool.heki.import-boundaries-defaults]\nignored-imports = [{ importer = \"pkg.cli\", imported = \"pkg.db\" }]\n",
            "error: pyproject.toml:5:1: unknown key `ignored-imports` in [tool.heki.import-boundaries-defaults]",
            "  = help: `ignored-imports` is now `exclude`: move its import pair tables into `exclude`, beside the module patterns of the importers it leaves out. A contract's `exclude` replaces the one of the defaults table, so a contract that set one of `exempt-importers` and `ignored-imports` while the defaults table set the other lists the entries of both".to_owned(),
            docs("configuration/#import-boundaries"),
            "",
        ),
        (
            "[[tool.heki.invalidation]]\nname = \"v\"\ntargets = [\"pkg.M.a\"]\ninvalidators = [\"pkg.M.reset\"]\nexempt-writers = [\"pkg.M.load\"]\n",
            "error: pyproject.toml:8:1: unknown key `exempt-writers` in [[tool.heki.invalidation]]",
            "  = help: `exempt-writers` is now `allowed-writers`: rename the key, its entries are the same".to_owned(),
            docs("configuration/#invalidation"),
            "",
        ),
    ];
    for (i, (config, error, help, section, included)) in cases.iter().enumerate() {
        let p = project(&format!("removed_contract_key_{i}"), config);
        if !included.is_empty() {
            p.write("c.toml", included);
        }
        fails_with(&p, &["check"], &[error, help, section]);
    }
    // A group of pair tables still writes them into `exclude`.
    let p = project(
        "removed_contract_key_group_tables",
        "[tool.heki.groups]\npairs = [{ importer = \"pkg.cli\", imported = \"pkg.db\" }]\n\n[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.cli\"]\nforbid-imports = [\"pkg.db\"]\nexclude = [\"@pairs\"]\n",
    );
    p.write("pkg/__init__.py", "")
        .write("pkg/db.py", "")
        .write("pkg/cli.py", "import pkg.db\n");
    let (code, stdout, stderr) = p.heki(&["check", "--select", "IMP201"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// Of two contract rules with a mistake each, the error is that of the rule listed first in
/// the check (`MUT201` before `MUT203`), whichever finishes first: the read target comes first
/// in the file and is not reported.
#[test]
fn contract_error_of_the_first_rule() {
    let config = "[[tool.heki.read-owners]]\nname = \"r\"\ntargets = ['M.attr[\"k\"]']\n\n[[tool.heki.write-owners]]\nname = \"s\"\ntargets = [\"fields\"]\n";
    let p = project("contract_first_rule_error", config);
    for _ in 0..3 {
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(
            stderr.contains("invalid write-owners target `fields`"),
            "{stderr}"
        );
        assert!(!stderr.contains("invalid read-owners target"), "{stderr}");
    }
}

/// A mistake inside a contract table names that table, also when tables of other kinds sit
/// between the tables of its own kind (the span of an array of tables covers them).
#[test]
fn contract_errors_name_their_table_between_tables_of_other_kinds() {
    let write = |name: &str, targets: &str| {
        format!(
            "[[tool.heki.write-owners]]\nname = \"{name}\"\ntargets = {targets}\nallowed-writers = [\"pkg\"]\n\n"
        )
    };
    let read = |body: &str| format!("[[tool.heki.read-owners]]\nname = \"r\"\n{body}\n\n");
    let call = |body: &str| format!("[[tool.heki.call-owners]]\nname = \"c\"\n{body}\n\n");
    let cases: [(String, &[&str]); 4] = [
        // A function table key the target does not take.
        (
            write("a", "[\"pkg.A.x\"]")
                + &call(
                    "targets = [\"pkg.A.x\"]\nforbidden-callers = [{ classes = { modules = [\"pkg\"] }, attributes = \"_*\" }]",
                )
                + &write("b", "[\"pkg.A.y\"]"),
            &[
                "invalid `forbidden-callers` in [[tool.heki.call-owners]]",
                "  = help: `forbidden-callers` takes",
                &docs("configuration/#call-owners"),
            ],
        ),
        // A string where a list is expected.
        (
            write("a", "[\"pkg.A.x\"]")
                + &read("targets = \"pkg.A.x\"")
                + &write("b", "[\"pkg.A.y\"]"),
            &[
                "invalid `targets` in [[tool.heki.read-owners]]: invalid type: string",
                "  = help: `targets` takes an array",
                &docs("configuration/#read-owners"),
            ],
        ),
        // An unknown key.
        (
            write("a", "[\"pkg.A.x\"]")
                + &call("targets = [\"pkg.A.x\"]\nnope = 1")
                + &write("b", "[\"pkg.A.y\"]"),
            &[
                "unknown key `nope` in [[tool.heki.call-owners]]",
                &docs("configuration/#call-owners"),
            ],
        ),
        // Two kinds around a third.
        (
            write("a", "[\"pkg.A.x\"]")
                + &read("targets = [\"pkg.A.x\"]")
                + &call("targets = \"pkg.A.x\"")
                + &read("targets = [\"pkg.A.y\"]")
                + &write("b", "[\"pkg.A.y\"]"),
            &[
                "invalid `targets` in [[tool.heki.call-owners]]: invalid type: string",
                "  = help: `targets` takes an array",
                &docs("configuration/#call-owners"),
            ],
        ),
    ];
    for (n, (tables, lines)) in cases.iter().enumerate() {
        let p = project(&format!("contract_error_between_kinds_{n}"), tables);
        let (code, stdout, stderr) = p.heki(&["check"]);
        assert_eq!(code, 2, "{n}: {stdout}{stderr}");
        assert!(!stderr.contains("invalid `write-owners`"), "{n}: {stderr}");
        for line in *lines {
            assert!(stderr.contains(line), "{n}: no `{line}` in:\n{stderr}");
        }
    }
}

/// Paths, files, baselines, snapshots, and profiles: the file, and what to do with it.
#[test]
fn file_errors_say_what_to_do_with_the_file() {
    let p = project("file_shapes", "");
    fails_with(
        &p,
        &["check", "missing.py"],
        &[
            "error: path `missing.py` does not exist",
            "  = help: pass files or directories that exist, relative to the working directory: `heki check src tests`",
            &docs("cli-reference/#heki-check"),
        ],
    );
    fails_with(
        &p,
        &["check", "--target-version", "py39"],
        &[
            "error: unknown target version `py39` (expected py311..py315)",
            "  = help: heki checks Python 3.11 to 3.15: `target-version = \"py312\"`, or `--target-version py312`",
        ],
    );
    let baselines = docs("adoption/#ratchet-baselines");
    let rewrite = "  = help: repair the file, or delete or rename it and record it again with `heki check --update-baseline`";
    p.write("b.toml", "version = 9\n");
    fails_with(
        &p,
        &["check", "--baseline", "b.toml"],
        &[
            "error: b.toml: the baseline has version 9; this heki reads versions 1 to 8",
            rewrite,
            &baselines,
        ],
    );
    // Groups: only version 4 has them, each needs a reason, and an entry names a declared one.
    let reasons = docs("adoption/#reasons-for-entries");
    let group = "[[groups]]\nname = \"legacy\"\nreason = \"Predates the rule.\"\n\n";
    let entry = |group: &str| {
        format!(
            "[[entries]]\npath = \"a.py\"\nqualname = \"f\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\ngroup = \"{group}\"\n"
        )
    };
    let group_cases = [
        (
            format!("version = 3\n\n{group}"),
            "error: b.toml: the baseline has groups, which version 3 does not have",
            "  = help: set `version = 7`, or remove the groups",
        ),
        (
            format!("version = 3\n\n{}", entry("legacy")),
            "error: b.toml: the baseline has groups, which version 3 does not have",
            "  = help: set `version = 7`, or remove the groups",
        ),
        (
            format!("version = 4\n\n{group}{group}"),
            "error: b.toml: the baseline declares group `legacy` more than once",
            "  = help: keep one `[[groups]]` of the name",
        ),
        (
            "version = 4\n\n[[groups]]\nname = \"legacy\"\nreason = \" \"\n".to_owned(),
            "error: b.toml: baseline group `legacy` has a blank reason",
            "  = help: say why the entries of the group are allowed",
        ),
        (
            format!("version = 4\n\n{group}{}", entry("other")),
            "error: b.toml: baseline entry a.py::f EFF101 `time.sleep` is in group `other`, which no `[[groups]]` declares",
            "  = help: declare the group with a `name` and a `reason`, or name a declared one",
        ),
    ];
    for (text, error, help) in group_cases {
        p.write("b.toml", &text);
        for args in [
            &["check", "--baseline", "b.toml"][..],
            &["check", "--baseline", "b.toml", "--update-baseline"],
        ] {
            fails_with(&p, args, &[error, help, &reasons]);
        }
    }
    p.write("b.toml", "version = 4\n\n[[groups]]\nname = \"legacy\"\n");
    fails_with(
        &p,
        &["check", "--baseline", "b.toml"],
        &[
            "error: b.toml: invalid baseline: missing field `reason`",
            rewrite,
        ],
    );
    p.write("b.toml", "version = [\n");
    fails_with(
        &p,
        &["check", "--baseline", "b.toml"],
        &[
            "error: b.toml: invalid baseline: unclosed array, expected `]`",
            rewrite,
        ],
    );
    // Updating reads the baseline first, so the repair advice is the only way out.
    fails_with(
        &p,
        &["check", "--baseline", "b.toml", "--update-baseline"],
        &[
            "error: b.toml: invalid baseline: unclosed array, expected `]`",
            rewrite,
        ],
    );
    fails_with(
        &p,
        &["check", "--update-baseline"],
        &[
            "error: `--update-baseline` needs a baseline file",
            "  = help: name it with `--baseline <path>`, or set `baseline` in the configuration",
            &baselines,
        ],
    );
    let snapshots = docs("adoption/#effect-snapshots-mut103");
    p.write(".heki-summary-snapshot.json", "{");
    fails_with(
        &p,
        &["check", "--extend-select", "MUT103"],
        &[
            "error: .heki-summary-snapshot.json: invalid summary snapshot: EOF while parsing an object at line 1 column 1",
            "  = help: `heki snapshot --write` writes the summary snapshot of the project again (`MUT103` compares with it)",
            &snapshots,
        ],
    );
    p.write(
        ".heki-summary-snapshot.json",
        "{\"version\": 999, \"functions\": {}}",
    );
    fails_with(
        &p,
        &["check", "--extend-select", "MUT103"],
        &[
            "error: .heki-summary-snapshot.json: the summary snapshot has version 999; this heki writes version 2",
            &snapshots,
        ],
    );
    std::fs::remove_file(p.dir.join(".heki-summary-snapshot.json")).unwrap();
    // A removed option is refused like any unknown one.
    let (code, _, stderr) = p.heki(&["check", "--profile", "p.txt"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("unexpected argument '--profile'"),
        "{stderr}"
    );
    // A file that does not parse is a report among the others, with what to do with it.
    p.write("b.py", "def f(:\n");
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stdout.contains(
            "b.py:1:7: invalid-syntax [error] syntax error: Expected a parameter or the end of the parameter list (2 error(s))\n  |\n1 | def f(:\n  |       ^\n  = help: fix the syntax error, or exclude the file with `extend-exclude`\n"
        ),
        "{stdout}"
    );
    // A file that is not UTF-8 too.
    std::fs::write(p.dir.join("b.py"), b"x = '\xff'\n").unwrap();
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stdout.contains(
            "b.py:1:1: invalid-syntax [error] the file is not text in its encoding: stream did not contain valid UTF-8\n"
        ) && stdout.contains("  = help: save the file as UTF-8 text and change or remove an encoding declaration (`# -*- coding: ... -*-`) that names another encoding, or exclude the file with `extend-exclude`\n"),
        "{stdout}"
    );
}

/// `--output-format json` writes the error as an object on stdout, the text on stderr.
#[test]
fn json_output_writes_the_error_object() {
    let p = project("json_error", "[tool.heki.lint]\nselect = [\"MUT999\"]\n");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 2);
    let v: Value = serde_json::from_str(&stdout).unwrap();
    let error = &v["error"];
    assert_eq!(
        error["message"],
        "unknown rule selector `MUT999` in `lint.select`"
    );
    assert_eq!(
        (&error["path"], &error["line"], &error["column"]),
        (&"pyproject.toml".into(), &5.into(), &11.into())
    );
    assert_eq!(error["candidates"][0], "MUT119");
    assert_eq!(
        error["docs"],
        format!("{SITE}configuration/#rule-selection-toolhekilint")
    );
    assert_eq!(
        error["help"][2],
        "`heki rule --all` lists every rule, with its code and name"
    );
    assert!(
        stderr.starts_with("error: pyproject.toml:5:11: unknown rule selector"),
        "{stderr}"
    );
}

/// `heki inspect` offers the functions whose names look like the one it was given.
#[test]
fn inspect_offers_the_nearest_functions() {
    let p = project("inspect_shapes", "");
    let section = docs("coding-agents/#what-a-function-does-heki-inspect-experimental");
    let (code, _, stderr) = p.heki(&["inspect", "a.handlr"]);
    assert_eq!(code, 2);
    for line in [
        "error: no function of the project is named `a.handlr`",
        "  = help: did you mean `a.handler`?",
        "  = help: name a function as `module.function`, `module.Class.method`, `module:Class.method`, `path.py::NAME`, or `path.py:LINE`",
        &section,
        "  a.handler  a.py:4",
    ] {
        assert!(stderr.contains(&format!("{line}\n")), "{line}: {stderr}");
    }
    let (code, _, stderr) = p.heki(&["inspect", "zz.py:3"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("  = help: name a Python file `heki check` checks, relative to the working directory, or pass its directory as a path\n"),
        "{stderr}"
    );
}

/// `required-version` stops a heki that does not satisfy it before any other key is read, a bad
/// specifier is a value error, and an unknown key that is not near a known one points to it.
#[test]
fn required_version_and_keys_of_a_newer_heki() {
    let running = env!("CARGO_PKG_VERSION");
    let p = project(
        "required_version",
        "[tool.heki]\nrequired-version = \">=99\"\nfuture-key = 1\n",
    );
    fails_with(
        &p,
        &["check"],
        &[
            &format!(
                "error: pyproject.toml:5:20: this is heki {running}, but the configuration requires `>=99`"
            ),
            "5 | required-version = \">=99\"",
            "  = help: install a heki that satisfies `>=99`",
            &docs("configuration/#requiring-a-heki-version"),
        ],
    );
    let p = project(
        "required_version_ok",
        "[tool.heki]\nrequired-version = \">=0.1, <99\"\n",
    );
    let (code, stdout, stderr) = p.heki(&["check", "--no-heuristic"]);
    assert_ne!(code, 2, "{stdout}{stderr}");
    let p = project(
        "required_version_bad",
        "[tool.heki]\nrequired-version = \"newer\"\n",
    );
    fails_with(
        &p,
        &["check"],
        &[
            "error: pyproject.toml:5:20: invalid `required-version` in [tool.heki]: `newer` is not accepted: each comma-separated clause is an operator (`==`, `!=`, `>=`, `>`, `<=`, `<`, `~=`, `===`) and a release of digits and dots, such as `>=0.2.4, <0.3`; pre-, post-, and development-release suffixes are not accepted",
            "  = help: `required-version` takes a string, for example: `required-version = \">=0.2\"`",
        ],
    );
    for (name, spec) in [
        ("garbage", ">=0.2garbage"),
        ("post", ">=0.2.4.post1"),
        ("rc", "==0.2.4rc1"),
        ("dev", "<0.3.dev0"),
        ("empty_part", ">=0..2"),
    ] {
        let p = project(
            &format!("required_version_{name}"),
            &format!("[tool.heki]\nrequired-version = \"{spec}\"\n"),
        );
        fails_with(
            &p,
            &["check"],
            &[&format!(
                "error: pyproject.toml:5:20: invalid `required-version` in [tool.heki]: `{spec}` is not accepted: each comma-separated clause is an operator (`==`, `!=`, `>=`, `>`, `<=`, `<`, `~=`, `===`) and a release of digits and dots, such as `>=0.2.4, <0.3`; pre-, post-, and development-release suffixes are not accepted"
            )],
        );
    }
    let p = project(
        "required_version_wildcard",
        "[tool.heki]\nrequired-version = \"==0.*, !=0.1.*, ~=0.1\"\n",
    );
    let (code, stdout, stderr) = p.heki(&["check", "--no-heuristic"]);
    assert_ne!(code, 2, "{stdout}{stderr}");
    let p = project(
        "required_version_not_string",
        "[tool.heki]\nrequired-version = 3\n",
    );
    fails_with(
        &p,
        &["check"],
        &["error: pyproject.toml:5:20: invalid `required-version`"],
    );
    let p = project("newer_key", "[tool.heki]\nunmatched-targets = \"report\"\n");
    fails_with(
        &p,
        &["check"],
        &[
            "error: pyproject.toml:5:1: unknown key `unmatched-targets` in [tool.heki]",
            &format!(
                "  = help: `unmatched-targets` may be a key of a newer heki than {running}: `required-version`"
            ),
        ],
    );
    let p = project("typo_key", "[tool.heki]\nbaselin = \"b.toml\"\n");
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(stderr.contains("did you mean `baseline`?"), "{stderr}");
    assert!(!stderr.contains("newer heki"), "{stderr}");
}

/// `heki version` prints the version, and with `--changelog` the section of CHANGELOG.md for this version.
#[test]
fn version_prints_the_changelog_of_the_release() {
    let p = project("version_cmd", "");
    let (code, out, _) = p.heki(&["version"]);
    assert_eq!(code, 0);
    assert_eq!(out, format!("heki {}\n", env!("CARGO_PKG_VERSION")));
    let (code, out, _) = p.heki(&["version", "--changelog"]);
    assert_eq!(code, 0);
    let changelog = common::repo_file("CHANGELOG.md");
    let heading = format!("\n## [{}]", env!("CARGO_PKG_VERSION"));
    let rest = &changelog[changelog.find(&heading).unwrap() + 1..];
    let section = rest[..rest[3..].find("\n## [").map_or(rest.len(), |n| n + 3)].trim_end();
    assert!(
        out.starts_with(&format!("heki {}\n\n## [", env!("CARGO_PKG_VERSION"))),
        "{out}"
    );
    assert!(out.ends_with(&format!("{section}\n")), "{out}");
    // `--color always`: the name and the changelog's headings in bold; the text is the plain one.
    let (code, colored, _) = p.heki(&["version", "--changelog", "--color", "always"]);
    assert_eq!(code, 0);
    let (bold, reset) = (common::esc::BOLD, common::esc::RESET);
    assert!(
        colored.starts_with(&format!(
            "{bold}heki{reset} {}\n\n{bold}## [",
            env!("CARGO_PKG_VERSION")
        )),
        "{colored}"
    );
    assert_eq!(common::uncolored(&colored), out);
    assert_eq!(
        p.heki(&["version", "--changelog", "--color", "never"]).1,
        out
    );
}

/// `heki rule --removed` lists every code heki no longer has, with its old name, what became of
/// it and the rule that has its reports now, as a table and as JSON, and the JSON of the rule
/// that has them lists them in `replaces`: a project maps old suppression comments and
/// selections from it.
#[test]
fn the_removed_codes_are_listed_with_the_rule_that_has_their_reports() {
    let p = project("removed_rules_listed", "");
    let (code, text, _) = p.heki(&["rule", "--removed", "--color", "never"]);
    assert_eq!(code, 0);
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    assert_eq!(lines.len(), 6, "{text}");
    for (line, words) in lines.iter().zip([
        &["Code", "Name", "Now", "What became of it"][..],
        &["MUT109", "MUT208", "`MUT109` is now `MUT208`"],
        &[
            "EFF111",
            "async-possibly-blocking-call",
            "EFF101",
            "heuristic tier of `EFF101`",
        ],
        &[
            "EFF113",
            "loop-possible-db-query",
            "EFF103",
            "heuristic tier of `EFF103`",
        ],
        &[
            "IMP301",
            "development-dependency-at-import-time",
            "was removed: ty's",
        ],
        &[
            "EFF202",
            "path-boundary-violation",
            "`EFF202` (path-boundary-violation) was removed: a project test or a fixture",
        ],
    ]) {
        for word in words {
            assert!(line.contains(word), "{word}: {line}");
        }
    }

    let (code, out, _) = p.heki(&["rule", "--removed", "--output-format", "json"]);
    assert_eq!(code, 0);
    let removed: Value = serde_json::from_str(&out).unwrap();
    let row = |r: &Value| {
        let s = |k: &str| r[k].as_str().map(str::to_owned);
        (s("code"), s("name"), s("how"), s("now"))
    };
    let some = |s: &str| Some(s.to_owned());
    let rows: Vec<_> = removed.as_array().unwrap().iter().map(row).collect();
    let mut109 = (some("MUT109"), None, some("renamed"), some("MUT208"));
    let eff111 = (
        some("EFF111"),
        some("async-possibly-blocking-call"),
        some("folded"),
        some("EFF101"),
    );
    let eff113 = (
        some("EFF113"),
        some("loop-possible-db-query"),
        some("folded"),
        some("EFF103"),
    );
    let imp301 = (
        some("IMP301"),
        some("development-dependency-at-import-time"),
        some("removed"),
        None,
    );
    let eff202 = (
        some("EFF202"),
        some("path-boundary-violation"),
        some("removed"),
        None,
    );
    assert_eq!(
        rows,
        [
            mut109.clone(),
            eff111.clone(),
            eff113.clone(),
            imp301,
            eff202
        ]
    );
    let note = removed[0]["note"].as_str().unwrap();
    assert_eq!(
        note,
        "`MUT109` is now `MUT208` (write-without-invalidation): write `MUT208`"
    );

    // The rule that has the reports of a removed code names it, and the others name none.
    let (_, out, _) = p.heki(&["rule", "--all", "--output-format", "json"]);
    let rules: Vec<Value> = serde_json::from_str(&out).unwrap();
    let replaces = |code: &str| -> Vec<_> {
        let rule = rules.iter().find(|r| r["code"] == code).unwrap();
        rule["replaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(row)
            .collect()
    };
    assert_eq!(replaces("MUT208"), [mut109]);
    assert_eq!(replaces("EFF101"), [eff111]);
    assert_eq!(replaces("EFF103"), [eff113]);
    let others = (rules.iter())
        .filter(|r| !["MUT208", "EFF101", "EFF103"].contains(&r["code"].as_str().unwrap()));
    assert!(others.clone().count() > 50);
    assert!(
        others
            .into_iter()
            .all(|r| r["replaces"] == Value::Array(Vec::new()))
    );

    // `--removed` lists, it names no rule.
    let (code, _, stderr) = p.heki(&["rule", "--removed", "--all"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("cannot be used with"), "{stderr}");
}

#[test]
fn invalid_targets_nested_in_exclusions_keep_their_location() {
    let p = Project::new("invalid_target_exclude");
    p.write("app.py", "class Store:\n    data = {}\n");
    let cases = [
        (
            "[[write-owners]]\nallowed-writers = [\"app\"]\ntargets = [{ classes = \"app.Store\", attributes = \"*\", exclude = [\"bad\"] }]\n",
            (3, 66),
        ),
        (
            "[[read-owners]]\nallowed-readers = [\"app\"]\ntargets = [{ classes = \"app.Store\", attributes = \"*\", exclude = [\"app.Store.data[\\\"k\\\"]\"] }]\n",
            (3, 66),
        ),
        (
            "[[write-owners]]\nallowed-writers = [\"app\"]\ntargets = [{ classes = \"app.Store\", attributes = \"fields\" }]\n\n[[write-owners]]\nallowed-writers = [\"app\"]\ntargets = [\"fields\"]\n",
            (7, 12),
        ),
        (
            "[[write-owners]]\nallowed-writers = [{ modules = [\"app\"], exclude = [\"bad\"] }]\ntargets = [\"bad\"]\n",
            (3, 12),
        ),
        (
            "[[write-owners]]\nallowed-writers = [{ modules = [\"app\"], exclude = [\"bad\"] }]\ntargets = [{ classes = \"app.Store\", attributes = \"*\", exclude = [\"bad\"] }]\n",
            (3, 66),
        ),
    ];
    for (config, (line, col)) in cases {
        p.write("heki.toml", config);
        let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
        assert_eq!(code, 2, "{stderr}");
        let json: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(json["error"]["path"], "heki.toml", "{stdout}");
        assert_eq!(json["error"]["line"], line, "{stdout}");
        assert_eq!(json["error"]["column"], col, "{stdout}");
    }
}

#[test]
fn inspect_contracts_preserves_non_target_key_locations() {
    let p = Project::new("inspect_contracts_target_key");
    p.write("app.py", "class Store:\n    data = {}\n");
    let cases = [
        (
            "[[effect-boundaries]]\nscopes = [\"app\"]\nforbid-writes = [\"bad\"]\n",
            (3, 18),
        ),
        (
            "[[write-owners]]\ntargets = [\"app.Store.data\"]\nguarded-by = \"bad\"\n",
            (3, 14),
        ),
    ];
    for (config, (line, col)) in cases {
        p.write("heki.toml", config);
        let (code, stdout, stderr) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
        assert_eq!(code, 2, "{stderr}");
        let json: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(json["error"]["path"], "heki.toml", "{stdout}");
        assert_eq!(json["error"]["line"], line, "{stdout}");
        assert_eq!(json["error"]["column"], col, "{stdout}");
    }
}
