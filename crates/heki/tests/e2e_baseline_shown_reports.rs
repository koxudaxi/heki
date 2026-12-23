//! A run with a Ratchet baseline end to end through the real binary: `check`, `--diff` and
//! `--fix` work from the one set of reports the run shows, so a report the baseline holds is
//! neither shown, previewed nor fixed, and a baseline that cannot be read stops the run before
//! a file is written. `--update-baseline` with `--select` keeps the entries of the rules the run
//! left out. A refused update offers no deletion of the baseline: `--accept-moves` gives the sites
//! of a renamed function or moved file the entry they left, with its group and reason, and
//! `--record-contract` records the findings of a new contract, while any other new finding still
//! refuses the update. A recorded suppression comment follows its code without an option.

mod common;

use common::Project;

/// A quadratic concatenation in a loop: an exact `OPT101` report with a safe fix.
const SLOW: &str = "def concat(items):\n    out = []\n    for x in items:\n        out = out + [x]\n    return out\n";
/// The same report in another function.
const SLOW_TOO: &str = "\n\ndef concat_too(items):\n    out = []\n    for x in items:\n        out = out + [x]\n    return out\n";
/// A call that always blocks the event loop: an exact `EFF101` report.
const BLOCKING: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

/// A project whose configuration names the baseline `base.toml` and selects the opt-in rule
/// `OPT101`.
fn with_baseline(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n[tool.heki.lint]\n\
         extend-select = [\"OPT101\"]\n",
    );
    p
}

fn record(p: &Project, args: &[&str]) {
    let mut all = vec!["--update-baseline"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// The baseline entries of `p` as `path rule`, sorted.
fn entries(p: &Project) -> Vec<String> {
    let base: toml::Value = toml::from_str(&p.read("base.toml")).unwrap();
    let field = |e: &toml::Value, name: &str| e[name].as_str().unwrap().to_owned();
    let mut out: Vec<String> = (base["entries"].as_array().into_iter().flatten())
        .map(|e| format!("{} {}", field(e, "path"), field(e, "rule_code")))
        .collect();
    out.sort();
    out
}

#[test]
fn a_report_the_baseline_holds_is_neither_shown_previewed_nor_fixed() {
    let p = with_baseline("baseline_fix_held");
    p.write("a.py", SLOW);
    record(&p, &[]);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    let (code, stdout, stderr) = p.check(&["--diff"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(
        stderr.contains("Would fix 0 issue(s) in 0 file(s)."),
        "{stderr}"
    );
    let (code, _, stderr) = p.check(&["--fix"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Fixed 0 issue(s) in 0 file(s)."),
        "{stderr}"
    );
    assert_eq!(p.read("a.py"), SLOW);

    // A report past the baseline is shown, previewed and fixed; the one it holds stays.
    p.write("a.py", &format!("{SLOW}{SLOW_TOO}"));
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.starts_with("a.py:11:9: OPT101 "), "{stdout}");
    assert_eq!(stdout.matches("OPT101").count(), 1, "{stdout}");
    let (code, stdout, stderr) = p.check(&["--diff"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        stdout.matches("+        out.append(x)").count(),
        1,
        "{stdout}"
    );
    assert!(stdout.contains("@@ -8,"), "{stdout}");
    let (code, _, stderr) = p.check(&["--fix"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Fixed 1 issue(s) in 1 file(s)."),
        "{stderr}"
    );
    let fixed = SLOW_TOO.replace("out = out + [x]", "out.append(x)");
    assert_eq!(p.read("a.py"), format!("{SLOW}{fixed}"));
}

/// Against a baseline a regression is shown wherever it is: a `--touched` run leaves the report
/// the baseline holds in the touched file, and counts the fix of the shown regression in the
/// other file as not applied.
#[test]
fn a_touched_run_fixes_only_what_it_shows_against_the_baseline() {
    let p = with_baseline("baseline_fix_touched");
    p.write("a.py", SLOW);
    record(&p, &[]);
    p.write("b.py", SLOW);
    let (code, stdout, stderr) = p.check(&["--touched", "a.py", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.starts_with("b.py:4:9: OPT101 "), "{stdout}");
    for args in [
        &["--diff", "--touched", "a.py"][..],
        &["--fix", "--touched", "a.py"],
    ] {
        let (_, stdout, stderr) = p.check(args);
        assert!(!stdout.contains("+++"), "{stdout}");
        assert!(
            stderr.contains("note: 1 fix(es) in files outside the touched ones not applied"),
            "{stderr}"
        );
        assert_eq!((p.read("a.py"), p.read("b.py")), (SLOW.into(), SLOW.into()));
    }
}

#[test]
fn a_baseline_that_cannot_be_read_stops_fix_and_diff_before_any_write() {
    let p = with_baseline("baseline_fix_broken");
    p.write("a.py", SLOW).write("base.toml", "version = [\n");
    for args in [&["--fix"][..], &["--diff"]] {
        let (code, stdout, stderr) = p.check(args);
        assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
        assert!(stderr.contains("base.toml"), "{stderr}");
        assert!(!stderr.contains("Fixed"), "{stderr}");
        assert_eq!(p.read("a.py"), SLOW);
    }
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    let (code, _, stderr) = p.check(&["--fix", "--update-baseline"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("`--update-baseline` needs a baseline file"),
        "{stderr}"
    );
    assert_eq!(p.read("a.py"), SLOW);
}

/// A run with `--select` judges only the entries of the rules it ran: it keeps the others, a
/// stale one and one of a deleted file among them, for a run of their rule to decide.
#[test]
fn an_update_with_select_keeps_the_entries_of_the_rules_it_left_out() {
    let p = with_baseline("baseline_update_select");
    let both = format!("{BLOCKING}\n\n{SLOW}");
    p.write("a.py", &both).write("gone.py", &both);
    record(&p, &[]);
    let full = p.read("base.toml");
    record(&p, &["--select", "OPT101"]);
    assert_eq!(p.read("base.toml"), full);
    assert_eq!(p.check(&[]).0, 0);

    // The fixed `OPT101` report and the deleted file's `OPT101` entry go; the `EFF101` entries
    // stay, the stale one of `a.py` too.
    p.write("a.py", "async def handler():\n    pass\n");
    std::fs::remove_file(p.dir.join("gone.py")).unwrap();
    record(&p, &["--select", "OPT101"]);
    assert_eq!(entries(&p), ["a.py EFF101", "gone.py EFF101"]);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("can shrink"), "{stderr}");
    record(&p, &[]);
    assert_eq!(entries(&p), Vec::<String>::new());
}

/// The order classes of a shop: `Order.status` and `Order.total`.
const MODELS: &str = "class Order:\n    def __init__(self) -> None:\n        self.status = \"new\"\n        self.total = 0\n";
/// A view that writes `Order.status` outside its write owners, in `legacy_cancel`.
const VIEWS: &str = "from shop.models import Order\n\n\ndef legacy_cancel(order: Order) -> None:\n    order.status = \"cancelled\"\n";

/// A shop whose `write-owners` contract `order-status` lets only `shop.store` write
/// `Order.status`, with `more` added to the configuration, and a baseline that records the write
/// of `legacy_cancel` in the group `legacy`.
fn shop(name: &str, more: &str) -> Project {
    let p = with_baseline(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [[tool.heki.write-owners]]\nname = \"order-status\"\n\
             targets = [\"shop.models.Order.status\"]\nallowed-writers = [\"shop.store.*\"]\n{more}"
        ),
    )
    .write("shop/__init__.py", "")
    .write("shop/models.py", MODELS)
    .write("shop/views.py", VIEWS)
    .write(
        "base.toml",
        "version = 8\ngroups = [\n  { name = \"legacy\", reason = \"cancelled before the store\" },\n]\n\
         entries = [\n  { rule_code = \"MUT201\", path = \"shop/views.py\", qualname = \"legacy_cancel\", \
         target = \"shop.models.Order.status\", heuristic = 1, contracts = [\"order-status\"], group = \"legacy\" },\n]\n",
    );
    assert_eq!(p.check(&[]).0, 0);
    p
}

/// The baseline entries of `p` as `path qualname target group`, sorted.
fn grouped(p: &Project) -> Vec<String> {
    let base: toml::Value = toml::from_str(&p.read("base.toml")).unwrap();
    let field =
        |e: &toml::Value, name: &str| e.get(name).map_or("-", |v| v.as_str().unwrap()).to_owned();
    let mut out: Vec<String> = (base["entries"].as_array().into_iter().flatten())
        .map(|e| {
            ["path", "qualname", "target", "group"]
                .map(|f| field(e, f))
                .join(" ")
        })
        .collect();
    out.sort();
    out
}

#[test]
fn accepted_moves_give_a_renamed_function_or_moved_file_its_entry_and_group() {
    let p = shop("baseline_moves", "");
    p.write(
        "shop/views.py",
        &VIEWS.replace("legacy_cancel", "cancel_old"),
    );
    let before = p.read("base.toml");
    // A plain update refuses the site in its new function, and its help offers no deletion.
    let (code, _, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "  = help: a Ratchet baseline only shrinks: fix the regressions reported above. A maintainer \
             who accepts a change records a renamed function or moved file with `heki check \
             --update-baseline --accept-moves`, and the old violations of a new contract with `heki \
             check --update-baseline --record-contract <name>`\n"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("delete"), "{stderr}");
    assert_eq!(p.read("base.toml"), before);
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "moved: baseline entry shop/views.py::legacy_cancel MUT201 `shop.models.Order.status` -> \
             shop/views.py::cancel_old (1 site(s))\n"
        ),
        "{stderr}"
    );
    assert_eq!(
        grouped(&p),
        ["shop/views.py cancel_old shop.models.Order.status legacy"]
    );
    assert!(
        p.read("base.toml")
            .contains("reason = \"cancelled before the store\"")
    );

    // A module moved to another package moves the same way.
    std::fs::remove_file(p.dir.join("shop/views.py")).unwrap();
    p.write("shop/legacy/__init__.py", "").write(
        "shop/legacy/views.py",
        &VIEWS.replace("legacy_cancel", "cancel_old"),
    );
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "moved: baseline entry shop/views.py::cancel_old MUT201 `shop.models.Order.status` -> \
             shop/legacy/views.py::cancel_old (1 site(s))\n"
        ),
        "{stderr}"
    );
    assert_eq!(
        grouped(&p),
        ["shop/legacy/views.py cancel_old shop.models.Order.status legacy"]
    );
    assert_eq!(p.check(&[]).0, 0);

    // One of two sites taken out into a helper of another module: the entry gives the helper
    // the site it no longer has and keeps the other.
    let two = "from shop.models import Order\n\n\ndef cancel_old(order: Order, other: Order) -> None:\n    order.status = \"cancelled\"\n    other.status = \"cancelled\"\n";
    p.write("shop/legacy/views.py", two).write(
        "base.toml",
        &p.read("base.toml")
            .replace("heuristic = 1", "count = 2, heuristic = 2"),
    );
    assert_eq!(p.check(&[]).0, 0);
    let helper = "from shop.models import Order\n\n\ndef cancel(order: Order) -> None:\n    order.status = \"cancelled\"\n";
    let one = "from shop.models import Order\nfrom shop.helpers import cancel\n\n\ndef cancel_old(order: Order, other: Order) -> None:\n    order.status = \"cancelled\"\n    cancel(other)\n";
    p.write("shop/helpers.py", helper)
        .write("shop/legacy/views.py", one);
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "moved: baseline entry shop/legacy/views.py::cancel_old MUT201 `shop.models.Order.status` -> \
             shop/helpers.py::cancel (1 site(s))\n"
        ),
        "{stderr}"
    );
    assert_eq!(
        grouped(&p),
        [
            "shop/helpers.py cancel shop.models.Order.status legacy",
            "shop/legacy/views.py cancel_old shop.models.Order.status legacy",
        ]
    );

    // An entry keeps one group, so the sites of entries in two groups never go to one key: the
    // two functions merged into one refuse the update.
    let entry = |path: &str, function: &str, group: &str| {
        format!(
            "  {{ rule_code = \"MUT201\", path = \"{path}\", qualname = \"{function}\", \
             target = \"shop.models.Order.status\", heuristic = 1, contracts = [\"order-status\"], \
             group = \"{group}\" }},\n"
        )
    };
    p.write(
        "base.toml",
        &format!(
            "version = 8\ngroups = [\n  {{ name = \"helpers\", reason = \"taken out\" }},\n  \
             {{ name = \"legacy\", reason = \"cancelled before the store\" }},\n]\nentries = [\n{}{}]\n",
            entry("shop/helpers.py", "cancel", "helpers"),
            entry("shop/legacy/views.py", "cancel_old", "legacy"),
        ),
    );
    assert_eq!(p.check(&[]).0, 0);
    let before = p.read("base.toml");
    std::fs::remove_file(p.dir.join("shop/helpers.py")).unwrap();
    p.write(
        "shop/legacy/views.py",
        &two.replace("cancel_old", "cancel_both"),
    );
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "note: baseline entry shop/legacy/views.py::cancel_both MUT201 `shop.models.Order.status` \
             allows 0 site(s), found 2\n"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("moved:"), "{stderr}");
    assert_eq!(p.read("base.toml"), before);

    // A function with an entry takes sites only from entries of its own group: the entry of
    // `sync`, merged into it, and not the earlier one of the removed helper.
    p.write(
        "base.toml",
        &format!(
            "version = 8\ngroups = [\n  {{ name = \"helpers\", reason = \"taken out\" }},\n  \
             {{ name = \"legacy\", reason = \"cancelled before the store\" }},\n]\nentries = [\n{}{}{}]\n",
            entry("shop/helpers.py", "cancel", "helpers"),
            entry("shop/legacy/views.py", "cancel_old", "legacy"),
            entry("shop/legacy/views.py", "sync", "legacy"),
        ),
    )
    .write("shop/legacy/views.py", two);
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "moved: baseline entry shop/legacy/views.py::sync MUT201 `shop.models.Order.status` -> \
             shop/legacy/views.py::cancel_old (1 site(s))\n"
        ),
        "{stderr}"
    );
    assert_eq!(
        grouped(&p),
        ["shop/legacy/views.py cancel_old shop.models.Order.status legacy"]
    );
}

/// The entry of the other code of a report's family supplies its key before any move does, so a
/// move into that key takes sites only from entries of the supplier's group.
#[test]
fn a_family_entry_keeps_the_group_of_the_sites_moved_to_its_reports() {
    let p = shop("baseline_moves_family", "unresolved = \"report\"\n");
    let untyped = "\n\ndef run(order):\n    order.status = \"a\"\n\n\ndef batch(order: Order) -> None:\n    order.status = \"b\"\n";
    let base = |batch: &str| {
        format!(
            "version = 8\ngroups = [\n  {{ name = \"batch\", reason = \"a nightly job\" }},\n  \
             {{ name = \"legacy\", reason = \"cancelled before the store\" }},\n]\nentries = [\n  \
             {{ rule_code = \"MUT201\", path = \"shop/views.py\", qualname = \"batch\", \
             target = \"shop.models.Order.status\", heuristic = 1, contracts = [\"order-status\"], \
             group = \"{batch}\" }},\n  \
             {{ rule_code = \"MUT201\", path = \"shop/views.py\", qualname = \"legacy_cancel\", \
             target = \"shop.models.Order.status\", heuristic = 1, contracts = [\"order-status\"], \
             group = \"legacy\" }},\n  \
             {{ rule_code = \"MUT205\", path = \"shop/views.py\", qualname = \"run\", target = \"status\", \
             heuristic = 1, contracts = [\"order-status\"], group = \"legacy\" }},\n]\n"
        )
    };
    p.write("shop/views.py", &format!("{VIEWS}{untyped}"))
        .write("base.toml", &base("batch"));
    assert_eq!(p.check(&[]).0, 0);
    // `run` is typed now and does the work of `batch`: its `MUT205` entry in `legacy` holds one
    // of its two `MUT201` reports, and the entry of `batch` in another group cannot give the other.
    let typed =
        "\n\ndef run(order: Order) -> None:\n    order.status = \"a\"\n    order.status = \"b\"\n";
    p.write("shop/views.py", &format!("{VIEWS}{typed}"));
    let before = p.read("base.toml");
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "note: baseline entry shop/views.py::run MUT201 `shop.models.Order.status` allows 1 \
             site(s), found 2\n"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("moved:"), "{stderr}");
    assert_eq!(p.read("base.toml"), before);
    // In the same group, the site moves.
    p.write("base.toml", &base("legacy"));
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "moved: baseline entry shop/views.py::batch MUT201 `shop.models.Order.status` -> \
             shop/views.py::run (1 site(s))\n"
        ),
        "{stderr}"
    );
    assert_eq!(
        grouped(&p),
        [
            "shop/views.py legacy_cancel shop.models.Order.status legacy",
            "shop/views.py run shop.models.Order.status legacy",
        ]
    );
}

/// A new finding that no entry gives a site to refuses the update with `--accept-moves` too, and
/// the run shows only that one: a second new site of the moved target, a site of a target no
/// entry has, and a site of an entry in a file the run leaves out.
#[test]
fn a_new_finding_without_a_move_still_refuses_the_update() {
    let p = shop(
        "baseline_moves_refused",
        "\n[[tool.heki.write-owners]]\nname = \"order-total\"\n\
         targets = [\"shop.models.Order.total\"]\nallowed-writers = [\"shop.store.*\"]\n",
    );
    let before = p.read("base.toml");
    let views = "from shop.models import Order\n\n\ndef cancel_old(order: Order) -> None:\n    order.status = \"cancelled\"\n\n\ndef reopen(order: Order) -> None:\n    order.status = \"new\"\n\n\ndef discount(order: Order) -> None:\n    order.total = 0\n";
    p.write("shop/views.py", views);
    let (code, stdout, stderr) = p.check(&[
        "--update-baseline",
        "--accept-moves",
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("not updated: 2 entry(ies) grew"),
        "{stderr}"
    );
    let notes: Vec<&str> = stderr.lines().filter(|l| l.starts_with("note: ")).collect();
    assert_eq!(
        notes,
        [
            "note: baseline entry shop/views.py::discount MUT201 `shop.models.Order.total` allows 0 site(s), found 1",
            "note: baseline entry shop/views.py::reopen MUT201 `shop.models.Order.status` allows 0 site(s), found 1",
        ],
        "{stderr}"
    );
    assert!(!stdout.contains("cancel_old"), "{stdout}");
    assert_eq!(stdout.matches("MUT201").count(), 2, "{stdout}");
    assert!(!stderr.contains("moved:"), "{stderr}");
    assert_eq!(p.read("base.toml"), before);

    // A run over `shop` decides no entry of `legacy/views.py`, so that entry gives nothing.
    std::fs::remove_file(p.dir.join("shop/views.py")).unwrap();
    p.write("legacy/__init__.py", "")
        .write("legacy/views.py", VIEWS)
        .write(
            "base.toml",
            &before.replace("shop/views.py", "legacy/views.py"),
        );
    assert_eq!(p.check(&[]).0, 0);
    let before = p.read("base.toml");
    p.write("shop/web/__init__.py", "").write(
        "shop/web/admin.py",
        &VIEWS.replace("legacy_cancel", "reopen"),
    );
    let (code, _, stderr) = p.check(&["shop", "--update-baseline", "--accept-moves"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("note: baseline entry shop/web/admin.py::reopen MUT201"),
        "{stderr}"
    );
    assert_eq!(p.read("base.toml"), before);
}

/// `--record-contract` records the old violations of a contract added after the baseline, and
/// refuses the new findings of other contracts and rules. A name no contract has is an error.
#[test]
fn a_recorded_contract_adds_only_its_own_findings() {
    let p = shop("baseline_record_contract", "");
    p.write(
        "shop/views.py",
        &format!("{VIEWS}\n\ndef legacy_discount(order: Order) -> None:\n    order.total = 0\n"),
    );
    assert_eq!(p.check(&[]).0, 0);
    let total = "\n[[tool.heki.write-owners]]\nname = \"order-total\"\n\
                 targets = [\"shop.models.Order.total\"]\nallowed-writers = [\"shop.store.*\"]\n";
    p.write(
        "pyproject.toml",
        &format!("{}{total}", p.read("pyproject.toml")),
    );
    let (code, _, stderr) = p.check(&["--update-baseline", "--record-contract", "order-totals"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains(
            "error: `--record-contract order-totals` names no contract of the configuration\n  \
             = help: give the `name` of a contract, as `heki inspect --contracts` lists them\n"
        ),
        "{stderr}"
    );
    // Both options change a baseline that exists: without one they record nothing.
    let recorded = p.read("base.toml");
    std::fs::remove_file(p.dir.join("base.toml")).unwrap();
    for option in ["--accept-moves", "--record-contract=order-total"] {
        let (code, _, stderr) = p.check(&["--update-baseline", option]);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.contains(
                "error: `--accept-moves` and `--record-contract` change the baseline `base.toml`, \
                 which does not exist\n  = help: restore the baseline, or record a first one with \
                 `heki check --baseline base.toml --update-baseline`\n"
            ),
            "{stderr}"
        );
        assert!(!p.dir.join("base.toml").exists());
    }
    p.write("base.toml", &recorded);
    // A new site of the older contract refuses the update.
    p.write("shop/admin.py", &VIEWS.replace("legacy_cancel", "reopen"));
    let before = p.read("base.toml");
    let (code, _, stderr) = p.check(&["--update-baseline", "--record-contract", "order-total"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("not updated: 1 entry(ies) grew"),
        "{stderr}"
    );
    assert!(
        stderr.contains("note: baseline entry shop/admin.py::reopen MUT201"),
        "{stderr}"
    );
    assert!(!stderr.contains("legacy_discount"), "{stderr}");
    assert_eq!(p.read("base.toml"), before);

    std::fs::remove_file(p.dir.join("shop/admin.py")).unwrap();
    let (code, _, stderr) = p.check(&["--update-baseline", "--record-contract", "order-total"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        grouped(&p),
        [
            "shop/views.py legacy_cancel shop.models.Order.status legacy",
            "shop/views.py legacy_discount shop.models.Order.total -",
        ]
    );
    assert!(
        p.read("base.toml")
            .contains("reason = \"cancelled before the store\"")
    );
    assert_eq!(p.check(&[]).0, 0);
}

/// `--accept-moves` finds an exact group pairing across multi-site and single-site moves even when
/// key order puts a single-site move ahead of a multi-site move.
#[test]
fn accepted_moves_pair_multi_site_and_single_site_regressions_across_groups() {
    let p = shop("baseline_moves_exact_pairing", "");
    let entry = |path: &str, function: &str, count: u32, group: &str| {
        let count_field = if count == 1 {
            String::new()
        } else {
            format!("count = {count}, ")
        };
        format!(
            "  {{ rule_code = \"MUT201\", path = \"{path}\", qualname = \"{function}\", \
             target = \"shop.models.Order.status\", {count_field}heuristic = {count}, \
             contracts = [\"order-status\"], group = \"{group}\" }},\n"
        )
    };
    p.write(
        "base.toml",
        &format!(
            "version = 8\ngroups = [\n  {{ name = \"batch\", reason = \"batch migration\" }},\n  \
             {{ name = \"legacy\", reason = \"cancelled before the store\" }},\n]\nentries = [\n{}{}]\n",
            entry("shop/a_old.py", "old_two", 2, "batch"),
            entry("shop/b_old.py", "old_one", 1, "legacy"),
        ),
    );
    std::fs::remove_file(p.dir.join("shop/views.py")).unwrap();
    p.write(
        "shop/a_new.py",
        "from shop.models import Order\n\n\ndef single_move(order: Order) -> None:\n    order.status = \"cancelled\"\n",
    )
    .write(
        "shop/z_new.py",
        "from shop.models import Order\n\n\ndef pair_move(order: Order, other: Order) -> None:\n    order.status = \"cancelled\"\n    other.status = \"cancelled\"\n",
    );
    let (code, _, stderr) = p.check(&["--update-baseline", "--accept-moves"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        grouped(&p),
        [
            "shop/a_new.py single_move shop.models.Order.status legacy",
            "shop/z_new.py pair_move shop.models.Order.status batch",
        ]
    );
    assert_eq!(p.check(&[]).0, 0);
}

/// A project whose baseline records a denied comment in `load` of `a.py`.
fn with_recorded_comment(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n[tool.heki.lint]\n\
         inline-suppressions = { deny = \"all\" }\n",
    )
    .write("a.py", &commented("load"));
    record(&p, &[]);
    p
}

/// A function `name` whose one line has a `# type: ignore` comment.
fn commented(name: &str) -> String {
    format!("def {name}(x):\n    return x.y  # type: ignore[attr-defined]\n")
}

/// The files and functions the baseline of `p` records.
fn recorded(p: &Project) -> Vec<String> {
    let base: toml::Value = toml::from_str(&p.read("base.toml")).unwrap();
    let field = |e: &toml::Value, name: &str| e[name].as_str().unwrap().to_owned();
    (base["entries"].as_array().into_iter().flatten())
        .map(|e| format!("{}::{}", field(e, "path"), field(e, "qualname")))
        .collect()
}

/// `heki check` shows no report, and `--update-baseline` moves the entry to `to`.
fn follows(p: &Project, to: &str) {
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(
        stderr.contains("note: baseline entry a.py::load"),
        "{stderr}"
    );
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let moved = format!(" -> {to} (1 site(s))\n");
    assert!(
        stderr.contains("moved: baseline entry a.py::load") && stderr.contains(&moved),
        "{stderr}"
    );
    assert_eq!(recorded(p), [to]);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("baseline entry"), "{stderr}");
}

#[test]
fn a_recorded_comment_follows_a_renamed_function() {
    let p = with_recorded_comment("comment_renamed_function");
    p.write("a.py", &commented("fetch"));
    follows(&p, "a.py::fetch");
}

#[test]
fn a_recorded_comment_follows_a_moved_file() {
    let p = with_recorded_comment("comment_moved_file");
    std::fs::create_dir(p.dir.join("new")).unwrap();
    std::fs::rename(p.dir.join("a.py"), p.dir.join("new/b.py")).unwrap();
    // A run over the new folder alone leaves the entry of the old file to a run that covers it.
    let (code, stdout, stderr) = p.heki(&["check", "new"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    let (code, _, _) = p.heki(&["check", "new", "--update-baseline"]);
    assert_eq!((code, recorded(&p)), (1, vec!["a.py::load".to_owned()]));
    follows(&p, "new/b.py::load");
}

#[test]
fn a_new_comment_is_no_move_while_the_old_function_exists() {
    let p = with_recorded_comment("comment_new");
    let fails = |file: &str| {
        for args in [&[][..], &["--update-baseline"]] {
            let (code, stdout, stderr) = p.check(args);
            assert_eq!(code, 1, "{stderr}");
            assert!(
                stdout.contains(&format!("{file}: inline-suppression")),
                "{stdout}"
            );
        }
        assert_eq!(recorded(&p), ["a.py::load"]);
    };
    // The comment of `load` was fixed, and another function got one.
    let fixed = "def load(x):\n    return x\n\n\n";
    p.write("a.py", &format!("{fixed}{}", commented("fetch")));
    fails("a.py:6:17");
    // A file that does not parse may still have the function.
    p.write("a.py", "def load(x:\n")
        .write("b.py", &commented("fetch"));
    fails("b.py:2:17");
    // One entry gives its site once, and only to the same comment.
    p.write("a.py", &commented("fetch"));
    fails("b.py:2:17");
    std::fs::remove_file(p.dir.join("b.py")).unwrap();
    p.write("a.py", "def fetch(x):\n    return x.y  # noqa: E501\n");
    fails("a.py:2:17");
}
