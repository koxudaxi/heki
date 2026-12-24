//! A declared contract runs whatever `select` says, a run says which contracts `ignore` turns off,
//! and JSON output holds every notice that fails the run.

mod common;

use common::Project;
use serde_json::Value;

/// A write-owners contract and an import wall, one violation of each.
const CONTRACTS: &str = "\
[[write-owners]]
name = \"order-status\"
targets = [\"shop.models.Order.status\"]
allowed-writers = [\"shop.store.*\"]

[[import-boundaries]]
name = \"domain-no-web\"
importers = [\"shop.domain\"]
forbid-imports = [\"shop.web.*\"]
";

fn shop(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write("shop/__init__.py", "")
        .write(
            "shop/models.py",
            "class Order:\n    def __init__(self) -> None:\n        self.status = 'new'\n",
        )
        .write(
            "shop/store.py",
            "from shop.models import Order\n\n\ndef pay(order: Order) -> None:\n    order.status = 'paid'\n",
        )
        .write("shop/domain.py", "from shop.web.views import cancel\n\n\ndef total() -> object:\n    return cancel\n")
        .write("shop/web/__init__.py", "")
        .write(
            "shop/web/views.py",
            "from shop.models import Order\n\n\ndef cancel(order: Order) -> None:\n    order.status = 'cancelled'\n",
        )
        .write("heki.toml", &format!("{config}{CONTRACTS}"));
    p
}

/// `heki check <args>` in JSON: the exit code, the rule of each record, and stderr.
fn codes(p: &Project, args: &[&str]) -> (i32, Vec<String>, String) {
    let (code, records, err) = records(p, args);
    let codes = records.iter().map(|r| r["rule_code"].as_str().unwrap());
    (code, codes.map(str::to_owned).collect(), err)
}

fn records(p: &Project, args: &[&str]) -> (i32, Vec<Value>, String) {
    let (code, out, err) = p.heki(&[&["check", "--output-format", "json"][..], args].concat());
    let records = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    (code, records, err)
}

fn warnings(err: &str) -> Vec<&str> {
    err.lines().filter(|l| l.starts_with("warning:")).collect()
}

/// The first line a text run with no report ends with.
fn closing(p: &Project, args: &[&str]) -> (i32, String) {
    let (code, out, err) = p.heki(&[&["check"][..], args].concat());
    let line = err.lines().find(|l| l.starts_with("Checked "));
    (code, line.unwrap_or(&out).to_owned())
}

#[test]
fn select_does_not_turn_contracts_off() {
    let p = shop("contracts_select", "");
    let both = ["IMP201", "MUT201"];
    for args in [&[][..], &["--select", "EFF101"], &["--select", "EFF"]] {
        let (code, codes, err) = codes(&p, args);
        assert_eq!(
            (code, &codes[..]),
            (1, &both.map(str::to_owned)[..]),
            "{err}"
        );
        assert!(warnings(&err).is_empty(), "{err}");
    }
    for (i, lint) in [
        "select = [\"EFF101\"]",
        "select = []",
        "select = []\nextend-select = [\"EFF\"]",
    ]
    .iter()
    .enumerate()
    {
        let p = shop(
            &format!("contracts_select_key_{i}"),
            &format!("[lint]\n{lint}\n\n"),
        );
        assert_eq!(codes(&p, &[]).1, both, "{lint}");
    }
}

/// A run of selected rules decides the entries of the contracts too, so an update records their
/// violations and keeps them.
#[test]
fn a_selected_run_records_the_violations_of_the_contracts() {
    let p = shop("contracts_select_baseline", "");
    let update = [
        "check",
        "--select",
        "EFF101",
        "--baseline",
        "b.toml",
        "--update-baseline",
    ];
    let (code, _, err) = p.heki(&update);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("(2 entries, 2 diagnostic(s))"), "{err}");
    let (code, codes, err) = codes(&p, &["--select", "EFF101", "--baseline", "b.toml"]);
    assert_eq!((code, codes.len()), (0, 0), "{err}");
}

/// Without a contract, `select` chooses all there is to run.
#[test]
fn select_in_a_project_without_contracts_says_nothing_of_them() {
    let p = shop("contracts_none", "");
    p.write("heki.toml", "");
    let (code, line) = closing(&p, &["--select", "EFF101", "--ignore", "MUT2"]);
    assert_eq!(
        (code, line.as_str()),
        (
            0,
            "Checked 6 file(s) (11 function(s)) with 1 rule(s) for blocking calls and other side \
             effects: no reports."
        )
    );
}

#[test]
fn an_ignored_contract_rule_is_named_and_counted() {
    let p = shop(
        "contracts_ignored",
        "[lint]\nignore = [\"MUT2\", \"IMP2\"]\n\n",
    );
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    let expected = [
        "warning: `lint.ignore` turns off `MUT201`, so the write-owners contract `order-status` is \
         not checked: take `MUT2` out of `lint.ignore`, or remove the contract",
        "warning: `lint.ignore` turns off `IMP201`, so the import-boundaries contract \
         `domain-no-web` is not checked: take `IMP2` out of `lint.ignore`, or remove the contract",
    ];
    assert_eq!(warnings(&err), expected);
    // No contract ran, so the line that says what was checked names none.
    assert!(
        err.contains("Checked 6 file(s)") && !err.contains("declared contracts"),
        "{err}"
    );
    // A warning fails no run, so the array stays empty.
    let (code, codes, err) = codes(&p, &[]);
    assert_eq!((code, codes.len()), (0, 0), "{err}");
    // Commands that report on no contract, a preview, and a baseline update warn too.
    for args in [
        &["check", "--diff"][..],
        &["check", "--baseline", "b.toml", "--update-baseline"],
        &["inspect", "--contracts"],
    ] {
        let (code, _, err) = p.heki(args);
        assert_eq!((code, warnings(&err)), (0, expected.to_vec()), "{args:?}");
    }
    // The command line turns a rule off as the configuration does; the warning is at the table.
    let p = shop("contracts_ignored_option", "");
    p.write("shop/domain.py", "def total() -> int:\n    return 0\n");
    let (code, line) = closing(&p, &["--ignore", "MUT2"]);
    assert_eq!(code, 0, "{line}");
    assert!(
        line.contains(" rule(s) and 1 of the 2 declared contracts for "),
        "{line}"
    );
    let (_, out, _) = p.heki(&["check", "--ignore", "MUT2", "--output-format", "github"]);
    assert_eq!(
        out,
        "::warning file=heki.toml,line=1,col=1,title=heki unchecked-contracts::`--ignore` turns off \
         `MUT201`, so the write-owners contract `order-status` is not checked: take `MUT2` out of \
         `--ignore`, or remove the contract\n"
    );
}

/// A table with a name is one of the declared contracts, whatever packages it stands for.
#[test]
fn a_table_with_a_name_is_told_and_counted_once() {
    let state = "class State:\n    value = 0\n";
    let p = shop("contracts_ignored_names", "");
    p.write("shop/domain.py", "")
        .write("org/billing/model.py", state)
        .write("org/orders/model.py", state);
    let table = |targets: &str| {
        format!(
            "[[write-owners]]\nname = \"domain-state\"\ntargets = [\"{targets}\"]\nallowed-writers = [\"org.*\"]\n\n[[import-boundaries]]\nname = \"no-json\"\nimporters = [\"org.*\"]\nforbid-imports = [\"json\"]\n"
        )
    };
    p.write("heki.toml", &table("org.{domain}.model.State.*"));
    let (code, _, err) = p.heki(&["check", "--ignore", "MUT2"]);
    let expected = "warning: `--ignore` turns off `MUT201`, so the write-owners contract \
                    `domain-state` is not checked: take `MUT2` out of `--ignore`, or remove the \
                    contract";
    assert_eq!((code, warnings(&err)), (0, vec![expected]));
    assert!(
        err.contains(" and 1 of the 2 declared contracts for "),
        "{err}"
    );
}

/// `unresolved` asks for the reports of a second rule, which a contract without the key does not.
#[test]
fn a_contract_whose_unresolved_mode_reports_nothing_is_named() {
    let table = |kind: &str, keys: &str, mode: &str| {
        format!("[[{kind}]]\nname = \"{kind}\"\n{keys}\n{mode}\n")
    };
    let calls = "targets = [\"shop.store.pay\"]\nallowed-callers = [\"shop.web.*\"]";
    let imports = "importers = [\"shop.models\"]\nforbid-imports = [\"shop.web.*\"]";
    let config = |mode: &str| {
        let ignore = "[lint]\nignore = [\"MUT207\", \"IMP202\"]\n\n";
        let owners = table("call-owners", calls, mode);
        format!(
            "{ignore}{owners}{}",
            table("import-boundaries", imports, mode)
        )
    };
    let p = shop("contracts_unresolved_ignored", "");
    p.write("heki.toml", &config("unresolved = \"report\""));
    let (code, _, err) = p.heki(&["check"]);
    let expected = [("call-owners", "MUT207"), ("import-boundaries", "IMP202")].map(|(kind, rule)| {
        format!(
            "warning: `lint.ignore` turns off `{rule}`, so `unresolved = \"report\"` of the {kind} \
             contract `{kind}` reports nothing: take `{rule}` out of `lint.ignore`, or set \
             `unresolved = \"ignore\"`"
        )
    });
    assert_eq!(
        (code, warnings(&err)),
        (0, expected.iter().map(String::as_str).collect())
    );
    p.write("heki.toml", &config(""));
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!((code, warnings(&err).len()), (0, 0), "{err}");
}

/// A contract with two rules is not checked only when both are off. With one of them off it is
/// checked in part, whichever that is. An owner contract has two unless it sets
/// `unresolved = "ignore"`.
#[test]
fn a_contract_is_off_when_every_rule_of_it_is() {
    let config = |lint: &str, mode: &str| {
        format!(
            "{lint}\n\n[[call-owners]]\nname = \"pay\"\ntargets = [\"shop.till.Till.ring_up\"]\nallowed-callers = []\n{mode}\n"
        )
    };
    let ignoring = |rule: &str, mode: &str| config(&format!("[lint]\nignore = [\"{rule}\"]"), mode);
    let p = shop("contracts_in_part", "");
    p.write(
        "shop/till.py",
        "class Till:\n    def ring_up(self) -> None:\n        return None\n",
    );
    let off = "warning: `lint.ignore` turns off `MUT204`, so the call-owners contract `pay` is not \
               checked: take `MUT204` out of `lint.ignore`, or remove the contract";
    let only = "warning: `lint.ignore` turns off `MUT204`, so the call-owners contract `pay` \
                reports only what heki cannot resolve (`MUT207`): take `MUT204` out of \
                `lint.ignore`, or remove the contract";
    let in_part = " and the declared contracts (1 in part) for ";
    for mode in ["", "unresolved = \"report\""] {
        // The object of the call has no known class.
        p.write("shop/domain.py", "def total(till):\n    till.ring_up()\n")
            .write("heki.toml", &ignoring("MUT204", mode));
        let (code, found, err) = codes(&p, &[]);
        assert_eq!((code, found), (1, vec!["MUT207".to_owned()]), "{err}");
        assert_eq!(warnings(&err), [only], "{mode}");
        p.write("shop/domain.py", "");
        for rule in ["MUT204", "MUT207"] {
            p.write("heki.toml", &ignoring(rule, mode));
            let line = closing(&p, &[]).1;
            assert!(line.contains(in_part), "{rule}, {mode}: {line}");
        }
        p.write("heki.toml", &ignoring("MUT2", mode));
        let (_, _, err) = p.heki(&["check"]);
        assert_eq!(
            warnings(&err),
            [off.replace("take `MUT204`", "take `MUT2`")]
        );
        assert!(!err.contains("declared contracts"), "{err}");
        let in_files = "[lint.per-file-ignores]\n\"shop/web/**\" = [\"MUT207\"]";
        p.write("heki.toml", &config(in_files, mode));
        let line = closing(&p, &[]).1;
        let except = " and the declared contracts (except where `lint.per-file-ignores` says) for ";
        assert!(line.contains(except), "{mode}: {line}");
    }
    p.write("heki.toml", &ignoring("MUT204", "unresolved = \"ignore\""));
    let (_, _, err) = p.heki(&["check"]);
    assert_eq!(warnings(&err), [off]);
}

/// The entries of a contract are judged while a rule it reports through runs, and the second rule
/// of its kind is none of a contract that asks for no such reports.
#[test]
fn the_entries_of_a_contract_that_is_off_are_not_judged() {
    let wall = "[[import-boundaries]]\nname = \"w\"\nimporters = [\"shpo.domain\"]\nforbid-imports = [\"json\"]\n";
    let owner =
        "[[call-owners]]\nname = \"o\"\ntargets = [\"shop.store.gone\"]\nallowed-callers = []\n";
    let p = shop("contracts_off_entries", "");
    for (contract, main, second) in [(wall, "IMP201", "IMP202"), (owner, "MUT204", "MUT207")] {
        for (mode, ignored, judged) in [
            ("ignore", main, false),
            ("ignore", second, true),
            ("report", main, true),
            ("report", second, true),
        ] {
            let config = format!("{contract}unresolved = \"{mode}\"\n");
            p.write("heki.toml", &config);
            let (code, _, err) = p.heki(&["check", "--select", "EFF101", "--ignore", ignored]);
            let named = err.lines().filter(|l| l.contains(" names no ")).count();
            let case = format!("{ignored}, {mode}: {err}");
            assert_eq!(
                (code, named),
                (i32::from(judged), usize::from(judged)),
                "{case}"
            );
            assert_eq!(err.contains("is not checked"), !judged, "{case}");
        }
    }
}

/// A per-file ignore is an exemption the configuration writes for some files: the contract is
/// checked in the others, and the closing line says where not.
#[test]
fn a_per_file_ignore_of_a_contract_rule_is_no_warning() {
    let p = shop(
        "contracts_per_file",
        "[lint.per-file-ignores]\n\"shop/web/**\" = [\"MUT201\"]\n\"shop/domain.py\" = [\"IMP201\"]\n\n",
    );
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!((code, warnings(&err).len()), (0, 0), "{err}");
    assert!(
        err.contains(
            " and the declared contracts (except where `lint.per-file-ignores` says) for "
        ),
        "{err}"
    );
}

#[test]
fn unchecked_contracts_says_what_an_ignored_contract_does() {
    let lint = |level: &str| {
        format!("[lint]\nignore = [\"MUT2\", \"IMP201\"]\nunchecked-contracts = \"{level}\"\n\n")
    };
    let p = shop("contracts_strict", &lint("error"));
    let (code, records, err) = records(&p, &[]);
    assert_eq!((code, records.len()), (1, 2), "{err}");
    let record = &records[0];
    assert_eq!(record["rule_code"], "unchecked-contracts");
    assert_eq!(record["rule_slug"], "unchecked-contracts");
    assert_eq!(record["path"], "heki.toml");
    assert_eq!((&record["line"], &record["column"]), (&5.into(), &1.into()));
    assert_eq!(
        (&record["severity"], &record["certainty"]),
        (&"error".into(), &"exact".into())
    );
    assert_eq!(record["fix"], Value::Null);
    let message = record["message"].as_str().unwrap();
    assert!(
        message.starts_with("`lint.ignore` turns off `MUT201`, so the write-owners contract"),
        "{message}"
    );
    assert!(err.contains(&format!("error: {message}")), "{err}");
    // The text formats keep the notice on stderr, where the summary points.
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.as_str()), (1, ""), "{err}");
    assert!(err.contains("the errors above fail the run."), "{err}");
    for (level, warned) in [("warning", 2), ("ignore", 0)] {
        p.write("heki.toml", &format!("{}{CONTRACTS}", lint(level)));
        let (code, codes, err) = codes(&p, &[]);
        assert_eq!((code, codes.len()), (0, 0), "{level}: {err}");
        assert_eq!(warnings(&err).len(), warned, "{level}: {err}");
    }
    let (_, _, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!(warnings(&err).len(), 0, "{err}");
    // `"ignore"` hides the warning, and the closing line still counts no contract.
    let (code, line) = closing(&p, &[]);
    assert!(code == 0 && !line.contains("declared contracts"), "{line}");
}

/// Every setting whose notice fails a run gives a record, after the reports.
#[test]
fn json_has_the_notice_that_fails_the_run() {
    // An entry that names nothing, beside a report of the code.
    let p = shop("notice_json_unmatched", "");
    let gone = "\n[[call-owners]]\nname = \"gone\"\ntargets = [\"shop.store.gone\"]\nallowed-callers = []\n";
    p.write("heki.toml", &format!("{CONTRACTS}{gone}"));
    let (code, found, err) = codes(&p, &[]);
    let expected = ["IMP201", "MUT201", "unmatched-contract-entries"];
    assert_eq!(
        (code, &found[..]),
        (1, &expected.map(str::to_owned)[..]),
        "{err}"
    );

    // An allowance nothing uses.
    let p = shop("notice_json_unused", "");
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"shop.models.Order.status\"]\nallowed-writers = [\"shop.*\", \"shop.domain.total\"]\nunused-allowances = \"error\"\n",
    );
    let (code, found, err) = codes(&p, &[]);
    assert_eq!(
        (code, found),
        (1, vec!["unused-allowances".to_owned()]),
        "{err}"
    );

    // The settings that judge a baseline, at the baseline file.
    let config = |lint: &str| format!("baseline = \"b.toml\"\n\n[lint]\n{lint}\n\n");
    let p = shop("notice_json_baseline", &config("baseline-exact = true"));
    let (code, _, err) = p.heki(&["check", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let recorded = p.read("b.toml");
    p.write(
        "b.toml",
        &recorded.replacen("target = ", "count = 2, target = ", 1),
    );
    assert_ne!(p.read("b.toml"), recorded, "{recorded}");
    let (code, found, err) = records(&p, &[]);
    assert_eq!((code, found.len()), (1, 1), "{err}");
    let place = (&found[0]["rule_code"], &found[0]["path"], &found[0]["line"]);
    assert_eq!(
        place,
        (&"baseline-exact".into(), &"b.toml".into(), &1.into())
    );

    // An update the run refuses, after the regression it refuses.
    p.write("b.toml", &recorded);
    p.write(
        "shop/domain.py",
        "from shop.models import Order\n\n\ndef total(order: Order) -> None:\n    order.status = 'x'\n",
    );
    let (code, found, err) = records(&p, &["--update-baseline"]);
    assert_eq!((code, found.len()), (1, 2), "{err}");
    assert_eq!(found[0]["rule_code"], "MUT201");
    assert_eq!(found[1]["rule_code"], "baseline-not-updated");
    assert_eq!(found[1]["path"], "b.toml");
    assert_eq!(p.read("b.toml"), recorded);

    // The entries of no group, and the one a fixed file leaves without a report.
    p.write("shop/domain.py", "def total() -> int:\n    return 0\n");
    for (setting, count) in [
        ("baseline-reasons = \"required\"", 2),
        ("report-unused-suppressions = true", 1),
    ] {
        p.write("heki.toml", &format!("{}{CONTRACTS}", config(setting)));
        let (code, found, err) = codes(&p, &[]);
        let name = setting.split(' ').next().unwrap();
        assert_eq!((code, found), (1, vec![name.to_owned(); count]), "{err}");
    }
}

/// The error of `heki check` with the configuration `config`: the exit code and stderr.
fn error_of(p: &Project, config: &str) -> (i32, String) {
    p.write("heki.toml", config);
    let (code, _, err) = p.heki(&["check"]);
    (code, err)
}

/// A contract that guards nothing, judges no code, or forbids nothing passes whatever the code
/// does, so it is an error, at its table.
#[test]
fn a_contract_that_checks_nothing_is_a_configuration_error() {
    let p = shop("contracts_empty", "");
    let empty = [
        ("write-owners", "targets = []", "targets"),
        (
            "write-owners",
            "allowed-writers = [\"shop.store\"]",
            "targets",
        ),
        ("read-owners", "targets = []", "targets"),
        ("call-owners", "allowed-callers = []", "targets"),
        (
            "invalidation",
            "invalidators = [\"shop.store.pay\"]",
            "targets",
        ),
        ("readonly-returns", "deep = true", "producers"),
        ("effect-boundaries", "forbid = [\"blocking\"]", "scopes"),
        (
            "import-boundaries",
            "importers = []\nforbid-imports = [\"shop.web\"]",
            "importers",
        ),
    ];
    for (kind, keys, key) in empty {
        let (code, err) = error_of(&p, &format!("\n[[{kind}]]\nname = \"c\"\n{keys}\n"));
        let said = format!("`{key}` of {kind} `c` lists nothing, so the contract checks nothing");
        assert!(code == 2 && err.contains(&said), "{kind}: {err}");
        assert!(err.contains("heki.toml:2:1"), "{kind}: {err}");
        assert!(
            err.contains(&format!("{key} = [")) && err.contains("remove the table"),
            "{kind}: {err}"
        );
    }
    let (code, err) = error_of(
        &p,
        "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.domain\"]\nallow-calls = [\"shop.store\"]\n",
    );
    assert!(
        code == 2
            && err.contains(
                "effect-boundaries `pure` forbids nothing, so the contract checks nothing"
            ),
        "{err}"
    );
    // Whatever it allows, whatever rules run, and whatever command reads it.
    let wrong = |said: &str| {
        for args in [
            &["check"][..],
            &["check", "--ignore", "EFF201"],
            &["inspect", "--contracts"],
            &["inspect", "--contracts", "--ignore", "EFF201"],
        ] {
            let (code, _, err) = p.heki(args);
            assert!(code == 2 && err.contains(said), "{args:?}: {err}");
        }
    };
    for list in ["reads", "writes"] {
        let keys =
            format!("scopes = [\"shop.domain\"]\nallow-{list} = [\"shop.models.Order.status\"]");
        p.write(
            "heki.toml",
            &format!("[[effect-boundaries]]\nname = \"pure\"\n{keys}\n"),
        );
        let said = format!("effect-boundaries `pure` sets `allow-{list}` but no `forbid-{list}`");
        wrong(&said);
    }
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.domain\"]\nforbid = [\"blokcing\"]\n",
    );
    wrong("unknown `forbid` token `blokcing` in effect-boundaries `pure`");
    // A table without `name` is named by its kind, and one of an included file at its place there.
    let (code, err) = error_of(&p, "[[write-owners]]\n");
    assert!(
        code == 2
            && err.contains("`targets` of a write-owners contract without `name` lists nothing"),
        "{err}"
    );
    p.write("walls.toml", "[[write-owners]]\nname = \"w\"\n");
    let (code, err) = error_of(&p, "include = [\"walls.toml\"]\n");
    assert!(
        code == 2
            && err.contains("`targets` of write-owners `w`")
            && err.contains("walls.toml:1:1"),
        "{err}"
    );
}

/// Without `importers` an import boundary judges every module, and a defaults table may give the
/// ban.
#[test]
fn a_contract_whose_defaults_say_what_it_checks_is_no_error() {
    let p = shop("contracts_not_empty", "");
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"every\"\nforbid-imports = [\"shop.web.*\"]\n\n[effect-boundaries-defaults]\nforbid = [\"blocking\"]\n\n[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.domain\"]\n",
    );
    let (code, codes, err) = codes(&p, &[]);
    assert_eq!((code, codes), (1, vec!["IMP201".to_owned()]), "{err}");
    assert!(warnings(&err).is_empty(), "{err}");
}

/// A defaults table whose keys no table takes is a warning, as a group no contract uses is.
#[test]
fn a_defaults_table_no_table_takes_is_warned_about() {
    let p = shop("defaults_unused", "");
    p.write(
        "shop/web/views.py",
        "def cancel() -> None:\n    return None\n",
    )
    .write("shop/domain.py", "")
    .write(
        "web.toml",
        "[write-owners-defaults]\nmessage = \"use the store\"\n",
    );
    let own = "\n[call-owners-defaults]\nmessage = \"m\"\n";
    let config = |lint: &str| format!("include = [\"web.toml\"]\n{lint}{own}\n{CONTRACTS}");
    p.write("heki.toml", &config(""));
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert_eq!(
        warnings(&err),
        [
            "warning: `call-owners-defaults` (heki.toml:3) is taken by no table: no `call-owners` \
             table leaves a key of it out",
            "warning: `write-owners-defaults` (web.toml:1) is taken by no table: the defaults of an \
             included file apply to the tables of that file",
        ]
    );
    p.write(
        "heki.toml",
        &config("\n[lint]\nunmatched-contract-entries = \"error\"\n"),
    );
    let (code, codes, err) = codes(&p, &[]);
    assert_eq!(
        (code, codes),
        (1, vec!["unmatched-contract-entries".to_owned(); 2]),
        "{err}"
    );
    // One table that takes a key of it is enough.
    p.write(
        "web.toml",
        "[write-owners-defaults]\nmessage = \"use the store\"\nfail = false\n\n[[write-owners]]\nname = \"w\"\ntargets = [\"shop.models.Order.status\"]\nallowed-writers = [\"shop.store\"]\nfail = true\n",
    )
    .write("heki.toml", "include = [\"web.toml\"]\n");
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!((code, warnings(&err).len()), (0, 0), "{err}");
}

/// An entry that may name a library is judged when its first name is a misspelled module of the
/// project, and only then.
#[test]
fn an_entry_with_a_misspelled_first_name_is_unmatched() {
    let p = shop("entries_misspelled", "");
    p.write(
        "shop/domain.py",
        "import json\n\n\ndef total() -> str:\n    return json.dumps(0)\n",
    );
    let walls = |imports: &str, calls: &str| {
        format!(
            "[[import-boundaries]]\nname = \"i\"\nimporters = [\"shop.domain\"]\nforbid-imports = {imports}\n\n[[effect-boundaries]]\nname = \"e\"\nscopes = [\"shop.domain\"]\nforbid-calls = {calls}\n"
        )
    };
    p.write(
        "heki.toml",
        &walls("[\"shpo.web.*\"]", "[\"shpo.web.views.cancel\"]"),
    );
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    let found = warnings(&err);
    assert_eq!(found.len(), 2, "{err}");
    for (kind, noun, like) in [
        ("import-boundaries", "module", "`shop.web.*` exists"),
        (
            "effect-boundaries",
            "function, method, or class",
            "`shop.web.views.cancel` exists",
        ),
    ] {
        let end = format!("names no {noun} in the analyzed files; {like}");
        assert!(
            found.iter().any(|w| w.contains(kind) && w.ends_with(&end)),
            "{kind}: {err}"
        );
    }
    let reads = "[[effect-boundaries]]\nname = \"r\"\nscopes = [\"shop.domain\"]\nforbid-reads = [\"shpo.models.Order.status\"]\n";
    p.write("heki.toml", reads);
    let (_, _, err) = p.heki(&["check"]);
    let found = warnings(&err);
    assert!(
        found.len() == 1
            && found[0].ends_with(
                "names no attribute in the analyzed files; `shop.models.Order.status` exists"
            ),
        "{err}"
    );
    // A library nothing imports yet, a name the correction of which names nothing, a bare name,
    // a module of the standard library, and one the files import are as written.
    p.write(
        "shop/store.py",
        "import shopt\n\n\ndef pay() -> object:\n    return shopt.web\n",
    );
    p.write(
        "heki.toml",
        &walls(
            "[\"requests.*\", \"shpo.gone\", \"shpo\", \"shopt.web\"]",
            "[\"json.loads\", \"shpo.web.views.gone\"]",
        ),
    );
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!((code, warnings(&err).len()), (0, 0), "{err}");
}

/// Whether an entry is a misspelling does not depend on how many entries are judged before it.
#[test]
fn a_misspelled_entry_is_found_wherever_it_stands() {
    let p = Project::new("entries_order");
    for i in 0..70 {
        p.write(&format!("m{i}/__init__.py"), "");
    }
    p.write("shop.py", "def load() -> list[int]:\n    return []\n");
    let others: Vec<String> = (0..65).map(|i| format!("\"lib{i}.a.b\"")).collect();
    let others = others.join(", ");
    for producers in [
        format!("\"shpo.load\", {others}"),
        format!("{others}, \"shpo.load\""),
    ] {
        p.write(
            "heki.toml",
            &format!("[[readonly-returns]]\nname = \"r\"\nproducers = [{producers}]\n"),
        );
        let (code, _, err) = p.heki(&["check"]);
        let found = err.lines().filter(|l| l.contains("`shpo.load`")).count();
        assert_eq!((code, found), (1, 1), "{err}");
        assert!(err.contains("`shop.load` exists"), "{err}");
    }
}

/// The import of a library counts in every scope, by name too, and in a stub: an entry naming it
/// is no misspelling of a module of the project.
#[test]
fn an_entry_of_a_library_imported_in_a_function_is_as_written() {
    let p = shop("entries_local_import", "");
    p.write("shop/web/__init__.py", "def load() -> list[int]:\n    return []\n")
        .write("shop/domain.py", "")
        .write(
            "heki.toml",
            "[lint]\nunmatched-contract-entries = \"error\"\n\n[[readonly-returns]]\nname = \"r\"\nproducers = [\"shopt.web.load\"]\n",
        );
    // Nothing imports it: a misspelling of `shop.web.load`.
    let (code, _, err) = p.heki(&["check"]);
    assert!(code == 1 && err.contains("`shop.web.load` exists"), "{err}");
    for body in [
        "import shopt.web\n\n    return shopt.web.load()",
        "from shopt.web import load\n\n    return load()",
        "import importlib\n\n    return importlib.import_module('shopt.web')",
    ] {
        p.write(
            "shop/store.py",
            &format!("def pay() -> object:\n    {body}\n"),
        );
        let (code, _, err) = p.heki(&["check"]);
        assert_eq!(code, 0, "{body}: {err}");
    }
    p.write("shop/store.py", "").write(
        "shop/api.pyi",
        "import shopt.web\n\nitems: shopt.web.Items\n",
    );
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!(code, 0, "{err}");
}

/// A configuration that reads only once (`--config <(...)`) gives the record of a notice too.
#[cfg(unix)]
#[test]
fn a_notice_of_a_configuration_from_a_pipe_is_a_record() {
    let p = shop("contracts_pipe", "");
    let config = format!(
        "[lint]\nignore = [\"MUT201\", \"IMP201\"]\nunchecked-contracts = \"error\"\n\n{CONTRACTS}"
    );
    let fifo = p.dir.join("config.fifo");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    assert!(made.unwrap().success());
    let args = [
        "check",
        "--config",
        "config.fifo",
        "--output-format",
        "json",
    ];
    let (code, out, err) = common::from_fifo(&p.dir, &args, &fifo, &config);
    let records: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!((code, records.len()), (1, 2), "{err}");
    let place = ["line", "column", "end_line", "end_column"].map(|key| records[0][key].as_u64());
    assert_eq!(place, [5, 1, 5, 1].map(Some));
}

/// Two classes with the same members, and a contract of each owner kind on those of `Order`.
const OWNERS: &str = "\
[[write-owners]]
name = \"order-status\"
targets = [\"shop.models.Order.status\"]
allowed-writers = [\"shop.store.*\"]

[[read-owners]]
name = \"order-total\"
targets = [\"shop.models.Order.total\"]
allowed-readers = [\"shop.store.*\"]

[[call-owners]]
name = \"order-close\"
targets = [\"shop.models.Order.close\"]
allowed-callers = [\"shop.store.*\"]
";

/// One access of each contract, on a value of the parameter `order`.
const ACCESSES: &str = "    order.status = 'paid'\n    print(order.total)\n    order.close()\n";

fn owners(name: &str, view: &str) -> Project {
    let class = |name: &str| {
        format!(
            "class {name}:\n    def __init__(self) -> None:\n        self.status = 'new'\n        self.total = 0\n        print(self.total)\n        self.close()\n\n    def close(self) -> None: ...\n"
        )
    };
    let models = format!("{}\n\n{}", class("Order"), class("Job"));
    let p = Project::new(name);
    p.write("shop/__init__.py", "")
        .write("shop/models.py", &models)
        .write("shop/store.py", "def pay() -> None: ...\n")
        .write("shop/view.py", view)
        .write("heki.toml", OWNERS);
    p
}

/// The names of the contracts a check of `p` says checked nothing.
fn checked_nothing(p: &Project, args: &[&str]) -> Vec<String> {
    let (_, _, err) = p.heki(&[&["check"][..], args].concat());
    let lines = warnings(&err)
        .into_iter()
        .filter(|l| l.contains(") checked no "));
    lines
        .map(|l| l.split('`').nth(1).unwrap().to_owned())
        .collect()
}

#[test]
fn a_contract_that_checks_nothing_and_passes_accesses_over_is_named() {
    let untyped = format!("def show(order) -> None:\n{ACCESSES}");
    let p = owners("contracts_nothing", &untyped);
    let expected = [
        ("write-owners `order-status`", 1, "write"),
        ("read-owners `order-total`", 6, "read"),
        ("call-owners `order-close`", 11, "call"),
    ]
    .map(|(contract, line, access)| {
        format!(
            "{contract} (heki.toml:{line}) checked no {access}: heki ties none to its `targets`, \
                 and passes over {access}s of the same names on objects of unknown type; `heki \
                 inspect --contracts` counts them, `unresolved = \"report\"` reports each"
        )
    });
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert_eq!(
        warnings(&err),
        expected.each_ref().map(|m| format!("warning: {m}"))
    );

    // The setting of every contract a run does not check says what it does.
    let lint = |level: &str| format!("{OWNERS}\n[lint]\nunchecked-contracts = \"{level}\"\n");
    p.write("heki.toml", &lint("error"));
    let (code, records, err) = records(&p, &[]);
    let said: Vec<_> = (records.iter())
        .map(|r| {
            (
                r["rule_code"].as_str().unwrap(),
                r["message"].as_str().unwrap(),
            )
        })
        .collect();
    let of_setting = expected
        .each_ref()
        .map(|m| ("unchecked-contracts", m.as_str()));
    assert_eq!((code, &said[..]), (1, &of_setting[..]), "{err}");
    p.write("heki.toml", &lint("ignore"));
    let (code, _, err) = p.heki(&["check"]);
    assert_eq!((code, warnings(&err).len()), (0, 0), "{err}");

    // A run over a part of the project cannot tell.
    p.write("heki.toml", OWNERS).write("notes/todo.py", "");
    assert_eq!(checked_nothing(&p, &[]).len(), 3);
    assert_eq!(checked_nothing(&p, &["shop"]), [""; 0]);
}

/// The contracts named are those whose wall has a hole: not one that nobody touches, that judges
/// an access, that reports each it cannot tie, or whose code is all allowed.
#[test]
fn a_contract_is_not_named_for_passing_over_what_it_need_not_judge() {
    let typed = "from shop.models import Order\n\n\n";
    let names = ["order-status", "order-total", "order-close"];
    for (at, (view, more, named)) in [
        // One access heki ties to a contract, allowed or not, says that it checks something.
        (format!("{typed}def show(order: Order) -> None:\n{ACCESSES}\n\ndef late(order) -> None:\n{ACCESSES}"), "", &names[..0]),
        // So does one on an object found by its class.
        (format!("{typed}def find[T](kind: type[T]) -> T: ...\n\n\ndef show() -> None:\n    order = find(Order)\n{ACCESSES}\n\ndef late(order) -> None:\n{ACCESSES}"), "", &[]),
        // Nobody touches the members, or only functions named like them.
        ("def show(order) -> None:\n    print(order.name)\n".to_owned(), "", &[]),
        // The object is of the class where it is built.
        (format!("{typed}def make() -> Order:\n    order = Order.__new__(Order)\n    order.status = 'new'\n    return order\n\n\ndef show(order) -> None:\n    order.status = 'paid'\n"), "", &names[..1]),
        (format!("def show(order) -> None:\n{ACCESSES}"), "unresolved = \"report\"", &[]),
        (format!("def show(order) -> None:\n{ACCESSES}"), "unresolved = \"ignore\"", &[]),
    ]
    .into_iter()
    .enumerate()
    {
        let p = owners(&format!("contracts_nothing_{at}"), &view);
        let config = OWNERS.replace("name = ", &format!("{more}\nname = "));
        p.write("heki.toml", &config);
        assert_eq!(checked_nothing(&p, &[]), named, "{at}");
    }

    // Every access is in allowed code. A write passed over uses no entry.
    let p = owners("contracts_nothing_allowed", "");
    p.write(
        "shop/store.py",
        &format!("def show(order) -> None:\n{ACCESSES}"),
    )
    .write(
        "heki.toml",
        &OWNERS.replace("name = ", "unused-allowances = \"warning\"\nname = "),
    );
    assert_eq!(checked_nothing(&p, &[]), [""; 0]);
    let (_, _, err) = p.heki(&["check"]);
    let unused =
        "write-owners `order-status` (from heki.toml:5; contract at heki.toml:1) allowed no access";
    assert!(err.contains(unused), "{err}");

    // A call of a function outside the classes of the project is no call of a method.
    let ban = "[[call-owners]]\nname = \"no-shell\"\ntargets = [\"subprocess.run\"]\nallowed-callers = []\n";
    p.write("shop/store.py", "def show(job) -> None:\n    job.run()\n")
        .write("heki.toml", ban);
    assert_eq!(checked_nothing(&p, &[]), [""; 0]);
}

/// A file for which `per-file-ignores` names the rule of an access is none the contract checks: the
/// warning follows the counts of `heki inspect --contracts`.
#[test]
fn a_contract_checks_nothing_where_its_rules_are_ignored() {
    let untyped = format!("def show(order) -> None:\n{ACCESSES}");
    let typed =
        format!("from shop.models import Order\n\n\ndef show(order: Order) -> None:\n{ACCESSES}");
    let p = owners("contracts_nothing_ignored", "");
    let [tied, untied] = [
        "\"MUT201\", \"MUT203\", \"MUT204\"",
        "\"MUT205\", \"MUT206\", \"MUT207\"",
    ];
    for (ignored, other, rules, named) in [
        (&untyped, "", "\"MUT\"", 0),
        (&untyped, "", untied, 0),
        (&untyped, "", tied, 3),
        (&typed, &untyped, "\"MUT\"", 3),
        (&typed, &untyped, tied, 3),
        (&typed, &untyped, untied, 0),
    ] {
        p.write("shop/view.py", ignored)
            .write("shop/other.py", other)
            .write(
                "heki.toml",
                &format!("{OWNERS}\n[lint.per-file-ignores]\n\"shop/view.py\" = [{rules}]\n"),
            );
        assert_eq!(checked_nothing(&p, &[]).len(), named, "{rules}\n{ignored}");
        let (_, out, err) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
        let report: Value = serde_json::from_str(&out).expect(&err);
        let holes = (report["contracts"].as_array().unwrap().iter())
            .filter(|c| c["checked_sites"] == 0 && c["unresolved_sites"] != 0)
            .count();
        assert_eq!(holes, named, "{out}");
    }
}

/// A read holding the lock of its contract is one the contract judges.
#[test]
fn a_contract_that_names_a_lock_checks_the_accesses_that_hold_it() {
    let p = Project::new("contracts_nothing_lock");
    p.write(
        "store.py",
        "import threading\n\nLOCK = threading.Lock()\nTOTAL = 0\n\n\ndef total() -> int:\n    with LOCK:\n        return TOTAL\n",
    )
    .write("heki.toml", "[[read-owners]]\nname = \"total\"\ntargets = [\"store:TOTAL\"]\nguarded-by = \"store.LOCK\"\n");
    assert_eq!(checked_nothing(&p, &[]), [""; 0]);
}

/// The line is one for a table, whatever its names stand for, and a run from the cache says it as
/// the change of a file makes it true.
#[test]
fn a_table_with_a_name_is_named_once_and_from_the_cache() {
    let untyped = format!("def show(order) -> None:\n{ACCESSES}");
    let p = owners("contracts_nothing_table", &untyped);
    p.write("till/__init__.py", "")
        .write("till/models.py", &p.read("shop/models.py"))
        .write("notes.py", "")
        .write("heki.toml", "[[write-owners]]\nname = \"status\"\ntargets = [\"{area}.models.Order.status\"]\nallowed-writers = [\"{area}.store.*\"]\n");
    let cache = common::fresh_dir("contracts_nothing_cache");
    let typed =
        format!("from shop.models import Order\n\n\ndef show(order: Order) -> None:\n{ACCESSES}");
    for (file, text, way, said) in [
        ("shop/view.py", &untyped, "cold", 1),
        ("notes.py", &"TODO = 1\n".to_owned(), "warm", 1),
        ("shop/view.py", &typed, "warm", 0),
        ("shop/view.py", &untyped, "warm", 1),
    ] {
        p.write(file, text);
        let ((_, _, err), took) = p.heki_incrementally(&cache, &["check"]);
        assert!(took.starts_with(way), "{file}: {took}");
        assert_eq!(
            err.matches("write-owners `status` (heki.toml:1) checked no write")
                .count(),
            said,
            "{err}"
        );
    }
}
