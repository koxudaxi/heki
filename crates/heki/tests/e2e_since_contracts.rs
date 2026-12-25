//! `heki check --since <ref>` asks under which contract the ref had a report: the reports of a
//! contract the change adds or tightens are new, and so are those of a file that moves behind
//! another wall. A contract that only moves or takes another entry keeps its old reports.
//! `--update-baseline --record-contract` records the reports a contract meets when it comes in, or
//! with `--since` those the ref has under it.

mod common;

use common::Project;
#[cfg(unix)]
use common::{fifo, fresh_dir, from_fifo};
use std::process::Command;

/// A Git repository with a project, whose last commit is what `--since` compares with.
struct Repo(Project);

impl Repo {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let r = Self(Project::new(&format!("since_contracts_{name}")));
        r.git(&["init", "-q", "-b", "main"]);
        r.edit(files).commit("base");
        r
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.0.dir)
            .output()
            .expect("run git");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {stderr}");
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    fn edit(&self, files: &[(&str, &str)]) -> &Self {
        for (path, text) in files {
            self.0.write(path, text);
        }
        self
    }

    /// `heki check --since HEAD` with `args` fails on the reports that start with `reports` and
    /// shows no other. Returns what it says on stderr.
    #[track_caller]
    fn fails_on(&self, args: &[&str], reports: &[&str]) -> String {
        let (code, stdout, stderr) = self.since(args);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert_eq!(stdout.lines().count(), reports.len(), "{stdout}");
        for (line, report) in stdout.lines().zip(reports) {
            assert!(line.starts_with(report), "{report}: {stdout}");
        }
        stderr
    }

    /// `heki check --since HEAD` with `args` shows nothing. Returns what it says on stderr.
    #[track_caller]
    fn passes(&self, args: &[&str]) -> String {
        let (code, stdout, stderr) = self.since(args);
        assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
        stderr
    }

    fn since(&self, args: &[&str]) -> (i32, String, String) {
        let since = ["check", "--since", "HEAD", "--output-format", "concise"];
        self.0.heki(&[&since[..], args].concat())
    }

    /// `heki check --update-baseline` with `args` succeeds. Returns its `recorded:` lines.
    #[track_caller]
    fn records(&self, args: &[&str]) -> Vec<String> {
        let (code, _, stderr) = self.update(args);
        assert_eq!(code, 0, "{stderr}");
        let lines = stderr.lines().filter(|line| line.starts_with("recorded:"));
        lines.map(str::to_owned).collect()
    }

    fn update(&self, args: &[&str]) -> (i32, String, String) {
        self.0
            .heki(&[&["check", "--update-baseline"], args].concat())
    }
}

const MODELS: &str = "\
class Order:
    status: str = \"open\"
    total: int = 0
";

const STORE: &str = "\
from shop.models import Order


def pay(order: Order) -> None:
    order.status = \"paid\"
";

const VIEWS: &str = "\
from shop.models import Order


def cancel(order: Order) -> None:
    order.status = \"cancelled\"
";

const DOMAIN: &str = "\
from shop.web.views import cancel


def close(order) -> None:
    cancel(order)
";

/// A shop whose view changes the status of an order, and whose domain imports the view.
const SHOP: &[(&str, &str)] = &[
    ("shop/__init__.py", ""),
    ("shop/models.py", MODELS),
    ("shop/store.py", STORE),
    ("shop/domain.py", DOMAIN),
    ("shop/web/__init__.py", ""),
    ("shop/web/views.py", VIEWS),
];

const STATUS: &str = "\
[[write-owners]]
name = \"order-status\"
targets = [\"shop.models.Order.status\"]
allowed-writers = [\"shop.store.*\"]
";

const NO_WEB: &str = "\
[[import-boundaries]]
name = \"domain-no-web\"
importers = [\"shop.domain\"]
forbid-imports = [\"shop.web.*\"]
";

/// The wall as it was before the views had to leave it.
const WIDE: &str = "\
[[write-owners]]
name = \"order-status\"
targets = [\"shop.models.Order.status\"]
allowed-writers = [\"shop.store.*\", \"shop.web.*\"]
";

const ADMIN: &str = "\
from shop.models import Order


def reopen(order: Order) -> None:
    order.status = \"open\"
";

const TOTAL: &str = "\
[[write-owners]]
name = \"order-total\"
targets = [\"shop.models.Order.total\"]
allowed-writers = [\"shop.store.*\"]
";

/// Code `--fix` rewrites.
const GROWS: &str = "\
def grow(items):
    out = []
    for i in items:
        out = out + [i]
    return out
";

const RECORDED: &str = "baseline = \"b.toml\"\n\n";

const WRITE: &str = "shop/web/views.py:5:5: MUT201 [error, heuristic]";
const IMPORT: &str = "shop/domain.py:1:28: IMP201 [error]";

#[test]
fn an_added_contract_shows_its_reports_in_old_code() {
    let r = Repo::new("added", SHOP);
    r.edit(&[("heki.toml", NO_WEB)]).commit("one wall");
    let both = format!("{NO_WEB}\n{STATUS}");
    r.edit(&[("heki.toml", &both)]);
    // The import was there under its contract.
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(
        stderr.contains("note: 1 report(s) were there at `HEAD`"),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "note: `HEAD` has no contract `order-status`, so its reports in code this change does not touch are shown too\n"
        ),
        "{stderr}"
    );
    // On a line the change adds, the note has nothing to explain.
    let moved = VIEWS.replace("\"cancelled\"", "\"gone\"");
    r.edit(&[("shop/web/views.py", &moved)]);
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(!stderr.contains("has no contract"), "{stderr}");
    // Once the contract is in the base, its report is an old one.
    r.commit("two walls");
    r.edit(&[("shop/web/views.py", VIEWS)]);
    r.passes(&[]);
}

#[test]
fn the_first_configuration_shows_the_reports_of_its_contracts() {
    let r = Repo::new("first", SHOP);
    r.edit(&[("heki.toml", &format!("{NO_WEB}\n{STATUS}"))]);
    let stderr = r.fails_on(&[], &[IMPORT, WRITE]);
    assert!(
        stderr.contains(
            "note: `HEAD` has no contracts `domain-no-web`, `order-status`, so their reports in"
        ),
        "{stderr}"
    );
    r.commit("walls");
    let after = format!("\n{DOMAIN}");
    r.edit(&[("shop/domain.py", &after)]);
    r.passes(&[]);
}

#[test]
fn a_recorded_report_of_an_added_contract_stays_recorded() {
    let r = Repo::new("recorded", SHOP);
    let configured = |contracts: &str| format!("baseline = \"b.toml\"\n\n{contracts}");
    r.edit(&[("heki.toml", &configured(NO_WEB))]);
    let update = ["check", "--update-baseline"];
    let (code, _, stderr) = r.0.heki(&update);
    assert_eq!(code, 0, "{stderr}");
    r.commit("one wall");
    r.edit(&[("heki.toml", &configured(&format!("{NO_WEB}\n{STATUS}")))]);
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(
        stderr.contains("; `--update-baseline --record-contract order-status` records them\n"),
        "{stderr}"
    );
    // A name heki derives needs quotes in a shell.
    let derived = STATUS.replace("name = \"order-status\"\n", "");
    let derived = derived.replace("status\"]", "status\", \"shop.models.Order.total\"]");
    r.edit(&[("heki.toml", &configured(&format!("{NO_WEB}\n{derived}")))]);
    let stderr = r.fails_on(&[], &[WRITE]);
    let name = "shop.models.Order.status +1";
    assert!(
        stderr.contains(&format!(
            "are shown too; `--update-baseline --record-contract '{name}'` records them\n"
        )),
        "{stderr}"
    );
    let (code, _, stderr) =
        r.0.heki(&[&update[..], &["--record-contract", name]].concat());
    assert_eq!(code, 0, "{stderr}");
    r.passes(&[]);
}

#[test]
fn a_tightened_contract_shows_the_reports_it_adds() {
    let wide = STATUS.replace(
        "[\"shop.store.*\"]",
        "[\"shop.store.*\", \"shop.web.views.*\"]",
    );
    let r = Repo::new("tightened", SHOP);
    r.edit(&[("heki.toml", &wide)]).commit("wide");
    r.passes(&[]);
    r.edit(&[("heki.toml", STATUS)]);
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(!stderr.contains("has no contract"), "{stderr}");
    // A contract that allows more has no new report.
    r.commit("narrow");
    r.edit(&[("heki.toml", &wide)]);
    r.passes(&[]);
}

/// Two contracts of one kind that forbid the same: an old report of one is none of the other.
#[test]
fn a_file_moved_behind_another_wall_breaks_that_wall() {
    let wall = |package: &str| {
        format!(
            "[[import-boundaries]]\nname = \"{package} does not import db\"\nimporters = [\"app.{package}.*\"]\nforbid-imports = [\"app.db.*\"]\n\n"
        )
    };
    let walls = [wall("api"), wall("domain")].concat();
    let report = "from app.db.store import query\n\n\ndef run() -> int:\n    return query()\n";
    let r = Repo::new(
        "moved",
        &[
            ("heki.toml", &walls),
            ("app/__init__.py", ""),
            ("app/api/__init__.py", ""),
            ("app/api/report.py", report),
            ("app/db/__init__.py", ""),
            ("app/db/store.py", "def query() -> int:\n    return 1\n"),
            ("app/domain/__init__.py", ""),
        ],
    );
    r.git(&["mv", "app/api/report.py", "app/api/reports.py"]);
    r.passes(&[]);
    r.git(&["mv", "app/api/reports.py", "app/domain/report.py"]);
    let crossing = ["app/domain/report.py:1:26: IMP201 [error]"];
    let stderr = r.fails_on(&[], &crossing);
    assert!(!stderr.contains("has no contract"), "{stderr}");
    r.fails_on(&["--locked-config"], &crossing);
    // One wall around both packages is the same wall on both sides of the move.
    let one = "[[import-boundaries]]\nname = \"no db\"\nimporters = [\"app.api.*\", \"app.domain.*\"]\nforbid-imports = [\"app.db.*\"]\n";
    r.git(&["mv", "app/domain/report.py", "app/api/report.py"]);
    r.edit(&[("heki.toml", one)]).commit("one wall");
    r.git(&["mv", "app/api/report.py", "app/domain/report.py"]);
    r.passes(&[]);
}

#[test]
fn a_contract_heki_names_keeps_its_reports_when_its_module_is_renamed() {
    let status = STATUS.replace("name = \"order-status\"\n", "");
    let r = Repo::new("derived", SHOP);
    r.edit(&[("heki.toml", &status)]).commit("wall");
    // One more entry changes the count in the name.
    let more = status.replace("status\"]", "status\", \"shop.models.Order.total\"]");
    r.edit(&[("heki.toml", &more)]);
    r.passes(&[]);
    // The entry names the module by its new name.
    let renamed = |text: &str| text.replace("shop.models", "shop.entities");
    r.git(&["mv", "shop/models.py", "shop/entities.py"]);
    r.edit(&[
        ("heki.toml", &renamed(&more)),
        ("shop/store.py", &renamed(STORE)),
        ("shop/web/views.py", &renamed(VIEWS)),
    ]);
    r.passes(&[]);
    // A name the project gives is the identity of the contract: another one is another contract.
    r.edit(&[("heki.toml", &renamed(STATUS))]);
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(
        stderr.contains("`HEAD` has no contract `order-status`"),
        "{stderr}"
    );
}

#[test]
fn a_contract_moved_to_an_included_file_keeps_its_reports() {
    let r = Repo::new("included", SHOP);
    r.edit(&[("heki.toml", STATUS)]).commit("wall");
    r.edit(&[
        ("heki.toml", "include = [\"walls/shop.toml\"]\n"),
        ("walls/shop.toml", STATUS),
    ]);
    r.passes(&[]);
    r.commit("included");
    // The base has the included file without the new wall.
    r.edit(&[("walls/shop.toml", &format!("{STATUS}\n{NO_WEB}"))]);
    r.fails_on(&[], &[IMPORT]);
}

#[test]
fn the_configuration_the_command_line_names_is_compared_too() {
    let r = Repo::new("named_file", SHOP);
    r.edit(&[("heki.toml", STATUS), ("ci/walls.toml", NO_WEB)])
        .commit("walls");
    let named = ["--config", "ci/walls.toml"];
    r.edit(&[("ci/walls.toml", &format!("{STATUS}\n{NO_WEB}"))]);
    r.fails_on(&named, &[WRITE]);
    // Another file of the project is none of its settings.
    r.git(&["checkout", "-q", "ci/walls.toml"]);
    r.edit(&[
        ("heki.toml", ""),
        ("shop/domain.py", &format!("\n{DOMAIN}")),
    ]);
    r.passes(&named);
}

#[test]
fn contracts_the_base_cannot_give_show_every_report_of_a_contract() {
    let waits = "import time\n\n\nasync def wait():\n    time.sleep(1)\n";
    let r = Repo::new("unreadable", SHOP);
    r.edit(&[("heki.toml", "[[write-owners]\n"), ("shop/wait.py", waits)])
        .commit("broken");
    r.edit(&[("heki.toml", STATUS)]);
    // The other reports are compared as ever.
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(
        stderr.contains(
            "note: heki could not read the contracts of `HEAD` (the configuration file is not valid TOML"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("so it shows every report of a contract, also those that were there"),
        "{stderr}"
    );
    assert!(!stderr.contains("has no contract"), "{stderr}");
    // One that heki refuses is none it can read: a contract that checks nothing, or a wrong one.
    let wrong =
        "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"shop.*\"]\nforbid = [\"waits\"]\n";
    for refused in [&STATUS.replace("\"shop.models.Order.status\"", ""), wrong] {
        r.edit(&[("heki.toml", refused)]).commit("refused");
        r.edit(&[("heki.toml", STATUS)]);
        let stderr = r.fails_on(&[], &[WRITE]);
        assert!(
            stderr.contains("note: heki could not read the contracts of `HEAD` ("),
            "{stderr}"
        );
    }
}

#[test]
fn a_locked_run_names_the_contracts_it_does_not_check() {
    let r = Repo::new("locked", SHOP);
    r.edit(&[("heki.toml", NO_WEB)]).commit("one wall");
    let locked = ["--locked-config"];
    r.edit(&[("heki.toml", &format!("{NO_WEB}\n{STATUS}"))]);
    let stderr = r.passes(&locked);
    assert!(
        stderr.contains(
            "`heki.toml` counts once it is merged. The contract `order-status` this change adds is not checked in this run: run `heki check` without `--locked-config` too\n"
        ),
        "{stderr}"
    );
    // One it edits is checked as the base has it.
    r.edit(&[("heki.toml", &NO_WEB.replace("shop.web.*", "shop.web.views"))]);
    let stderr = r.passes(&locked);
    assert!(stderr.contains("counts once it is merged\n"), "{stderr}");
    // Without a configuration at the base, every contract is an added one.
    r.git(&["rm", "-q", "--cached", "heki.toml"]);
    r.git(&["commit", "-q", "-m", "no configuration"]);
    r.edit(&[("heki.toml", &format!("{NO_WEB}\n{STATUS}"))]);
    let stderr = r.passes(&locked);
    assert!(
        stderr.contains("The contracts `domain-no-web`, `order-status` this change adds are not"),
        "{stderr}"
    );
    // One that cannot be read adds none.
    r.edit(&[("heki.toml", "[[write-owners]\n")]);
    let stderr = r.passes(&locked);
    assert!(stderr.contains("counts once it is merged\n"), "{stderr}");
}

/// The import of a file that no run analyzes is judged at the ref as it is now, whichever side leaves
/// the file out.
#[test]
fn an_import_of_a_file_left_out_is_old_as_far_as_the_ref_had_it() {
    let (names, leaves_out) = ([".hekiignore", ".gitignore"], "views.py\n");
    let r = Repo::new("left_out", SHOP);
    r.edit(&[("heki.toml", NO_WEB)]).commit("a wall");
    // The change leaves the file out.
    let old = "note: 1 report(s) were there at `HEAD` and do not fail this run\n";
    for name in names {
        r.edit(&[(name, leaves_out)]);
        let stderr = r.passes(&[]);
        assert!(stderr.contains(old), "{name}: {stderr}");
        r.git(&["clean", "-qfd"]);
    }
    // The ref left it out already, and a run with its settings does so whatever the change says.
    r.edit(&[(".hekiignore", leaves_out)]).commit("left out");
    let admin = "import shop.web.views\n";
    r.edit(&[("shop/domain.py", &format!("{DOMAIN}\n\n{admin}"))]);
    let new = ["shop/domain.py:8:8: IMP201 [error, heuristic]"];
    let left_out = "`shop.web.views` (shop/web/views.py, by an ignore file)";
    for (patterns, args) in [
        (leaves_out, &[][..]),
        (leaves_out, &["--locked-config"]),
        ("", &["--locked-config"]),
    ] {
        r.edit(&[(".hekiignore", patterns)]);
        let stderr = r.fails_on(args, &new);
        assert!(
            stderr.contains(old) && stderr.contains(left_out),
            "{args:?}: {stderr}"
        );
    }
    // Analyzed again, the file is one more that is not left out.
    let stderr = r.fails_on(&[], &["shop/domain.py:8:8: IMP201 [error]"]);
    assert!(!stderr.contains(left_out), "{stderr}");
}

/// `unchecked-contracts` says what the run does with what it does not check, whether the ref checked
/// it or not. A locked run takes the setting from the ref.
#[test]
fn what_a_run_does_not_check_is_no_report_to_compare() {
    let lint = |unchecked: &str, more: &str| {
        format!("[lint]\nunchecked-contracts = \"{unchecked}\"\n{more}\n{NO_WEB}")
    };
    let r = Repo::new("unchecked", SHOP);
    r.edit(&[("heki.toml", &lint("error", "")), ("shop/domain.py", "")])
        .commit("a wall");
    let off = "ignore = [\"IMP201\"]\n";
    let not_checked = "so the import-boundaries contract `domain-no-web` is not checked";
    // The change turns the wall off, and then what would say so.
    for (unchecked, code) in [("error", 1), ("warning", 0), ("ignore", 0)] {
        r.edit(&[("heki.toml", &lint(unchecked, off))]);
        let (found, stdout, stderr) = r.since(&[]);
        assert_eq!(
            (found, stdout.as_str()),
            (code, ""),
            "{unchecked}: {stderr}"
        );
        assert_eq!(
            stderr.contains(not_checked),
            unchecked != "ignore",
            "{stderr}"
        );
        let stderr = r.passes(&["--locked-config"]);
        assert!(!stderr.contains(not_checked), "{unchecked}: {stderr}");
    }
    // The ref had it off already.
    r.edit(&[("heki.toml", &lint("error", off))]).commit("off");
    for (unchecked, args, code) in [
        ("error", &[][..], 1),
        ("ignore", &[], 0),
        ("ignore", &["--locked-config"], 1),
    ] {
        r.edit(&[("heki.toml", &lint(unchecked, off)), ("notes.txt", "")]);
        let (found, stdout, stderr) = r.since(args);
        assert_eq!(
            (found, stdout.as_str()),
            (code, ""),
            "{unchecked} {args:?}: {stderr}"
        );
        assert_eq!(stderr.contains(not_checked), code == 1, "{stderr}");
    }
}

/// A call heki could not resolve at the base is the same report once it does, under the same
/// contract only.
#[test]
fn a_resolved_call_is_no_new_report_of_its_contract() {
    let contract = |name: &str| {
        format!(
            "[[call-owners]]\nname = \"{name}\"\ntargets = [\"app.Store.save\"]\nallowed-callers = [\"app.Store.*\"]\nunresolved = \"report\"\n"
        )
    };
    let app = |annotation: &str| {
        format!(
            "class Store:\n    def save(self):\n        return 1\n\n\ndef run(s{annotation}):\n    s.save()\n"
        )
    };
    let r = Repo::new(
        "resolved",
        &[("app.py", &app("")), ("heki.toml", &contract("saves"))],
    );
    r.edit(&[("app.py", &app(": Store"))]);
    r.passes(&["--heuristic"]);
    r.edit(&[("heki.toml", &contract("one store"))]);
    r.fails_on(&["--heuristic"], &["app.py:7:5: MUT204"]);
}

#[test]
fn a_fix_in_a_renamed_file_keeps_the_contracts_of_the_base() {
    let notes = "# One line of many.\n".repeat(20);
    let r = Repo::new("fixed", SHOP);
    r.edit(&[("heki.toml", NO_WEB), ("shop/old.py", &notes)])
        .commit("one wall");
    r.git(&["mv", "shop/old.py", "shop/new.py"]);
    r.edit(&[
        ("heki.toml", &format!("{NO_WEB}\n{STATUS}")),
        ("shop/new.py", &format!("{notes}{GROWS}")),
    ]);
    let stderr = r.fails_on(&["--fix"], &[WRITE]);
    assert!(stderr.contains("Fixed 1 issue(s)"), "{stderr}");
}

/// `--record-contract` is for the violations a contract meets when it comes in.
#[test]
fn a_contract_the_baseline_knows_records_no_new_violation() {
    let r = Repo::new("known", SHOP);
    r.edit(&[("heki.toml", &format!("{RECORDED}{STATUS}"))]);
    r.records(&[]);
    r.commit("recorded");
    let recorded = r.0.read("b.toml");
    let named = ["--record-contract", "order-status"];
    assert_eq!(r.records(&named), [""; 0]);
    r.edit(&[("shop/web/admin.py", ADMIN)]);
    let (code, _, stderr) = r.update(&named);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("not updated: 1 entry(ies) grew"),
        "{stderr}"
    );
    assert!(
        stderr.contains(
            "= help: the baseline has entries that are or may be of `order-status` already, so \
             `--record-contract` adds none: fix the new ones. To record those `<ref>` has, add \
             `--since <ref>`\n"
        ),
        "{stderr}"
    );
    assert_eq!(r.0.read("b.toml"), recorded);
    // The entries of an old file name no contract.
    let unnamed = "version = 6\n\n[[entries]]\nrule_code = \"MUT201\"\npath = \"shop/web/views.py\"\nqualname = \"cancel\"\ntarget = \"shop.models.Order.status\"\nheuristic = 1\n";
    r.edit(&[("b.toml", unnamed)]);
    let (code, _, stderr) = r.update(&named);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "add `--since <ref>`. An entry of a version 6 file may be of any contract of its rule: \
             `heki baseline upgrade` writes which\n"
        ),
        "{stderr}"
    );
}

#[test]
fn since_records_what_the_ref_has_under_the_edited_contract() {
    let r = Repo::new("since", SHOP);
    let walls = |status: &str| format!("{RECORDED}{status}\n{TOTAL}");
    r.edit(&[("heki.toml", &walls(WIDE)), ("shop/old.py", ADMIN)]);
    r.records(&[]);
    let gives = ADMIN.replace("status = \"open\"", "total = 0");
    r.edit(&[("shop/legacy.py", &gives)]).commit("recorded");
    // The contract has an entry already, and its edit makes the view of the base a violation.
    r.edit(&[("heki.toml", &walls(STATUS))]);
    let since = ["--since", "HEAD", "--record-contract", "order-status"];
    r.edit(&[("shop/web/admin.py", ADMIN)]);
    let (code, _, stderr) = r.update(&since);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "= help: with `--since HEAD`, `--record-contract` records only what `HEAD` has already: \
             fix the regressions reported above\n"
        ),
        "{stderr}"
    );
    assert!(
        stderr.contains("shop/web/admin.py::reopen MUT201"),
        "{stderr}"
    );
    std::fs::remove_file(r.0.dir.join("shop/web/admin.py")).unwrap();
    // The other contract is not named, so its violation still refuses the update.
    let (code, _, stderr) = r.update(&since);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("shop/legacy.py::reopen MUT201"), "{stderr}");
    let both = [&since[..], &["--record-contract", "order-total"]].concat();
    assert_eq!(
        r.records(&both),
        [
            "recorded: shop/legacy.py::reopen MUT201 `shop.models.Order.total` (1 site(s)) of `order-total`",
            "recorded: shop/web/views.py::cancel MUT201 `shop.models.Order.status` (1 site(s)) of `order-status`",
        ]
    );
    let (code, stdout, stderr) = r.0.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// The file may have been written by a version that named what a report reaches otherwise.
#[test]
fn a_recorded_line_names_an_entry_as_the_file_has_it_now() {
    let views = format!("{VIEWS}    order.total = 0\n");
    let every = STATUS.replace("Order.status", "Order.*");
    let old = |entries: &str| format!("version = 7\nwritten-by = \"0.30.0\"\n{entries}");
    let files = [
        ("heki.toml", &*format!("{RECORDED}{every}")),
        ("b.toml", &old("entries = []\n")),
        ("shop/web/views.py", &views),
    ];
    let r = Repo::new("rewritten", &[SHOP, &files[..]].concat());
    let recorded = |target: &str| {
        format!(
            "recorded: shop/web/views.py::cancel MUT201 `shop.models.Order.{target}` (1 site(s)) of `order-status`"
        )
    };
    let record = ["--record-contract", "order-status"];
    assert_eq!(r.records(&record), [recorded("status"), recorded("total")]);
    // The one site the old entry allows is no recorded one.
    let entry = "\n[[entries]]\nrule_code = \"MUT201\"\npath = \"shop/web/views.py\"\nqualname = \"cancel\"\ntarget = \"shop.models.Order.*\"\nheuristic = 1\ncontracts = [\"order-status\"]\n";
    r.edit(&[("b.toml", &old(entry))]);
    let since = [&["--since", "HEAD"], &record[..]].concat();
    assert_eq!(r.records(&since), [recorded("total")]);
}

#[test]
fn a_run_with_nothing_to_record_leaves_the_ref_alone() {
    let gone = format!("{ADMIN}\n\ndef only_there() -> int:\n    return 1\n");
    let r = Repo::new("nothing", SHOP);
    r.edit(&[
        ("heki.toml", &format!("{RECORDED}{WIDE}")),
        ("b.toml", "version = 8\nentries = []\n"),
        ("shop/web/admin.py", &gone),
    ])
    .commit("wide");
    r.edit(&[("shop/web/admin.py", ADMIN)]);
    let steps = ["--walk-steps", "steps.json"];
    let since = ["--since", "HEAD", "--record-contract", "order-status"];
    let analyzes_ref = |recorded: usize| {
        assert_eq!(r.records(&[&since[..], &steps].concat()).len(), recorded);
        r.0.read("steps.json").contains("only_there")
    };
    assert!(!analyzes_ref(0));
    r.edit(&[("heki.toml", &format!("{RECORDED}{STATUS}"))]);
    assert!(analyzes_ref(2));
}

#[test]
fn a_baseline_is_updated_with_since_only_to_record_a_contract() {
    let r = Repo::new("options", SHOP);
    r.edit(&[("heki.toml", STATUS)]);
    for option in ["--accept-moves", "--locked-config"] {
        let (code, _, stderr) = r.update(&["--since", "HEAD", option]);
        assert_eq!(code, 2, "{option}: {stderr}");
    }
    let (code, _, stderr) = r.update(&["--since", "HEAD"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains(
            "error: `--since` and `--update-baseline` go together only to record a contract\n  \
             = help: name the contract, as in `heki check --since HEAD --update-baseline \
             --record-contract <name>`, or leave out `--since`"
        ),
        "{stderr}"
    );
}

/// Two contracts may reach the same import, one of them more of its sites.
#[test]
fn a_report_is_old_only_as_far_as_its_own_contract_had_it() {
    let typed = "from typing import TYPE_CHECKING\n\nimport shop.web\n\nif TYPE_CHECKING:\n    import shop.web\n";
    let wall = |name: &str, more: &str| {
        format!(
            "[[import-boundaries]]\nname = \"{name}\"\nimporters = [\"shop.domain\"]\nforbid-imports = [\"shop.web\"]\n{more}\n"
        )
    };
    let (types, all) = ("type-checking = \"report\"\n", wall("all", ""));
    let r = Repo::new("each", SHOP);
    r.edit(&[
        ("shop/domain.py", typed),
        ("heki.toml", &format!("{}{all}", wall("types", types))),
    ])
    .commit("walls");
    r.passes(&[]);
    let tightened = [wall("types", types), wall("all", types)].concat();
    r.edit(&[("heki.toml", &tightened)]);
    r.fails_on(
        &[],
        &[
            "shop/domain.py:3:8: IMP201 [error]",
            "shop/domain.py:6:12: IMP201 [error, heuristic]",
        ],
    );
    // The other contract of a report may go, and leaves it an old one.
    r.edit(&[("heki.toml", &wall("types", types))]);
    r.passes(&[]);
}

/// A report counts a site once, under the first of its contracts.
#[test]
fn a_report_stays_an_old_one_without_the_contract_it_was_counted_under() {
    let bound = |name: &str, calls: &str| {
        format!(
            "[[effect-boundaries]]\nname = \"{name}\"\nscopes = [\"app.run\"]\nforbid-calls = [\"{calls}\"]\n"
        )
    };
    let app = "import net\n\n\ndef run():\n    net.get()\n    net.post()\n    return net.get()\n";
    let net = "def get():\n    return 1\n\n\ndef post():\n    return 1\n";
    let both = [bound("any", "net.*"), bound("get", "net.get")].concat();
    let files = [("app.py", app), ("net.py", net), ("heki.toml", &*both)];
    let r = Repo::new("counted_once", &files);
    r.edit(&[("heki.toml", &bound("get", "net.get"))]);
    r.passes(&[]);
}

/// What one contract allows is no room for more of what another forbids.
#[test]
fn a_report_grows_for_each_of_its_contracts_by_itself() {
    let boundary = |name: &str, more: &str| {
        format!(
            "[[effect-boundaries]]\nname = \"{name}\"\nscopes = [\"app.run\"]\nforbid = [\"sleep\"]\n{more}\n"
        )
    };
    let lenient = boundary("lenient", "allow-calls = [\"app.pause\"]\n");
    let walls = format!("{RECORDED}{}{lenient}", boundary("strict", ""));
    let run = |body: &str| {
        format!("import time\n\n\ndef pause():\n    time.sleep(1)\n\n\ndef run():\n{body}")
    };
    let files = [
        ("heki.toml", &*walls),
        ("b.toml", "version = 8\nentries = []\n"),
        ("app.py", &run("    time.sleep(1)\n    pause()\n")),
    ];
    let r = Repo::new("allowances", &files);
    r.edit(&[("app.py", &run("    pause()\n    time.sleep(1)\n"))]);
    r.passes(&[]);
    // As many sites as before, and one more that the second boundary does not allow.
    r.edit(&[("app.py", &run("    time.sleep(1)\n    time.sleep(2)\n"))]);
    r.fails_on(&[], &["app.py:9:5: EFF201 [error, heuristic]"]);
    let record = ["--since", "HEAD", "--record-contract"];
    let both = [&record[..], &["strict", "--record-contract", "lenient"]].concat();
    let (code, _, stderr) = r.update(&both);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("not updated: 1 entry(ies) grew"),
        "{stderr}"
    );
}

/// The writes of a call are one report, which each contract counts as far as it forbids them.
#[test]
fn a_write_behind_a_call_grows_for_each_of_its_contracts_by_itself() {
    let writes = |reopen: &str, close: &str| {
        format!(
            "from shop.models import Order\n\n\ndef _reopen(order: Order) -> None:\n    {reopen}\n\n\ndef _close(order: Order) -> None:\n{close}    _reopen(order)\n\n\ndef run(order: Order) -> None:\n    _close(order)\n"
        )
    };
    let write = "    order.status = \"closed\"\n";
    let owners = |name: &str, writers: &str| {
        format!(
            "[[write-owners]]\nname = \"{name}\"\ntargets = [\"shop.models.Order.status\"]\nallowed-writers = [{writers}]\n\n"
        )
    };
    let strict = owners("strict", "\"shop.store.*\", \"shop.web.*\"");
    let writers = "\"shop.store.*\", \"shop.web.*\", \"shop.admin._reopen\"";
    let r = Repo::new("writes", SHOP);
    r.edit(&[
        (
            "heki.toml",
            &format!("{strict}{}", owners("lenient", writers)),
        ),
        ("shop/admin.py", &writes("order.status = \"open\"", write)),
    ])
    .commit("walls");
    r.passes(&[]);
    r.edit(&[("shop/admin.py", &writes("pass", &write.repeat(2)))]);
    r.fails_on(&[], &["shop/admin.py:15:5: MUT201 [error, heuristic]"]);
}

/// Two contracts of one target share the report of a call, and one of them allows a write of it.
#[test]
fn a_shared_report_counts_for_each_contract_only_what_it_finds() {
    let owners = |name: &str, more: &str| {
        format!(
            "[[write-owners]]\nname = \"{name}\"\ntargets = [\"shop.models.Order.*\"]\nallowed-writers = [\"shop.store.*\", \"shop.web.*\"{more}]\n\n"
        )
    };
    let walls = |more: &str| {
        format!(
            "{RECORDED}{}{}",
            owners("first", more),
            owners("second", "")
        )
    };
    let admin = |fills: &str| {
        format!(
            "from shop.models import Order\n\n\ndef _open(order: Order) -> None:\n    order.status = \"open\"\n\n\ndef _fill(order: Order) -> None:\n    order.total = 1\n    {fills}\n\n\ndef run(order: Order) -> None:\n    _fill(order)\n\n\ndef reopen(order: Order) -> None:\n    _open(order)\n"
        )
    };
    let allows = walls(", \"shop.admin._open\"");
    let r = Repo::new("shared_report", SHOP);
    r.edit(&[
        ("heki.toml", &allows),
        ("b.toml", "version = 8\nentries = []\n"),
        ("shop/admin.py", &admin("_open(order)")),
    ])
    .commit("walls");
    r.passes(&[]);
    // The write of the status is new for the first contract, as old as it is for the second.
    r.edit(&[("heki.toml", &walls(""))]);
    let [run, reopen] = [14, 18].map(|n| format!("shop/admin.py:{n}:5: MUT201 [error, heuristic]"));
    r.fails_on(&[], &[&run, &reopen]);
    // So is a write that moves out of the helper it allows, and no update records that one.
    r.edit(&[
        ("heki.toml", &allows),
        ("shop/admin.py", &admin("order.status = \"open\"")),
    ]);
    r.fails_on(&[], &[&run]);
    let record = ["--since", "HEAD", "--record-contract", "first"];
    let (code, _, stderr) = r.update(&[&record[..], &["--record-contract", "second"]].concat());
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("shop/admin.py::run MUT201 `shop.models.Order.status`"),
        "{stderr}"
    );
}

/// Several contracts of a kind may have one name. What two of them find at one site is no
/// allowance for a second site.
#[test]
fn contracts_with_one_name_are_compared_one_by_one() {
    let twice = format!("{STATUS}\n{STATUS}");
    let r = Repo::new("one_name", &[SHOP, &[("heki.toml", &twice)]].concat());
    r.edit(&[("notes.txt", "")]);
    r.passes(&[]);
    let two_writes = format!("{VIEWS}    order.status = \"gone\"\n");
    for walls in [STATUS, &twice] {
        r.edit(&[("heki.toml", walls), ("shop/web/views.py", &two_writes)]);
        r.fails_on(
            &[],
            &[
                "shop/web/views.py:5:5: MUT201",
                "shop/web/views.py:6:5: MUT201",
            ],
        );
    }
}

/// One contract for the state of each package of `org`.
const DOMAINS: &str = "\
[[write-owners]]
name = \"domain-state\"
targets = [\"org.{domain}.model.State.*\"]
allowed-writers = [\"org.{domain}.store.*\"]
";

/// The package `org.<name>` with the state `id`, and a command of that state that writes it past
/// the store of the package.
fn add_domain(r: &Repo, name: &str, id: &str) {
    let command = format!(
        "from org.{name}.model import State\n\n\ndef run(state: State) -> None:\n    state.value = 1\n"
    );
    let model = format!("class State:\n    \"\"\"The state of {id}.\"\"\"\n\n    value = 0\n");
    r.edit(&[
        (&format!("org/{name}/model.py"), &model),
        (&format!("cli/{id}.py"), &command),
    ]);
}

/// The contracts of a table with a name are those of the packages each side has: a package that
/// comes, goes or is renamed is no reason to show the reports of another one, or its own again.
#[test]
fn a_package_that_comes_goes_or_is_renamed_leaves_the_reports_of_the_others_old() {
    let r = Repo::new("domains", &[("heki.toml", DOMAINS)]);
    for name in ["billing", "orders", "stock"] {
        add_domain(&r, name, name);
    }
    r.commit("packages");
    // A changed file that is no Python file has the contracts of the ref read, as written there.
    r.edit(&[("README.md", "A shop.\n")]);
    let old = "note: 3 report(s) were there at `HEAD` and do not fail this run";
    assert!(r.passes(&[]).contains(old));
    assert!(r.passes(&["--deny-wall-changes"]).contains(old));
    std::fs::remove_dir_all(r.0.dir.join("org/orders")).unwrap();
    std::fs::remove_file(r.0.dir.join("cli/orders.py")).unwrap();
    r.git(&["mv", "org/billing", "org/accounts"]);
    add_domain(&r, "accounts", "billing");
    add_domain(&r, "shipping", "shipping");
    r.git(&["add", "-A"]);
    let stderr = r.fails_on(&["--deny-wall-changes"], &["cli/shipping.py:5:5: MUT201"]);
    assert!(
        stderr.contains("note: 2 report(s) were there at `HEAD`") && !stderr.contains("error:"),
        "{stderr}"
    );
}

/// A contract of a table with a name counts by itself, as contracts written one by one do.
#[test]
fn a_write_another_package_guards_now_is_new() {
    let r = Repo::new("domains_shared", &[("heki.toml", DOMAINS)]);
    add_domain(&r, "billing", "billing");
    add_domain(&r, "orders", "orders");
    r.commit("packages");
    let model =
        "from org.billing.model import State as Base\n\n\nclass State(Base):\n    value = 0\n";
    r.edit(&[("org/orders/model.py", model)]);
    r.fails_on(&[], &["cli/orders.py:5:5: MUT201"]);
}

const UNTYPED: &str = "\
def put(x):
    x.value = 1


def show(x):
    return x.value


def save(x):
    x.save()
";

/// An access on an object of unknown class is of the table: a package that sorts first, one that
/// has the names too, and one that goes leave the reports of it old.
#[test]
fn a_report_on_an_object_of_unknown_class_is_of_no_package() {
    let model = "class State:\n    def __init__(self) -> None:\n        self.value = 0\n\n    def save(self) -> None:\n        print(self)\n";
    let old = "note: 3 report(s) were there at `HEAD` and do not fail this run";
    for mode in ["unique", "report"] {
        let tables = [
            ("write", "writers", "value"),
            ("read", "readers", "value"),
            ("call", "callers", "save"),
        ];
        let tables = tables.map(|(kind, who, member)| {
            format!(
                "[[{kind}-owners]]\nname = \"{kind}\"\ntargets = [\"org.{{domain}}.model.State.{member}\"]\nallowed-{who} = [\"org.{{domain}}.model.State.*\"]\nunresolved = \"{mode}\"\n"
            )
        });
        let r = Repo::new(
            &format!("no_package_{mode}"),
            &[
                ("heki.toml", &tables.concat()),
                ("org/c/model.py", model),
                ("app.py", UNTYPED),
            ],
        );
        r.edit(&[("org/b/model.py", model)]);
        assert!(r.passes(&[]).contains(old), "{mode}");
        r.commit("a second package");
        r.edit(&[("org/a/other.py", "X = 1\n")]);
        assert!(r.passes(&[]).contains(old), "{mode}");
        std::fs::remove_dir_all(r.0.dir.join("org/b")).unwrap();
        assert!(r.passes(&[]).contains(old), "{mode}");
        let more = format!("{UNTYPED}\n\ndef drop(x):\n    x.value = 2\n");
        r.edit(&[("app.py", &more)]);
        r.fails_on(&[], &["app.py:14:5: MUT205"]);
    }
}

/// An entry of `independent` without the name is of no package either, whatever its modules import.
#[test]
fn an_import_of_an_entry_without_the_name_is_of_no_package() {
    let apart = "[[import-boundaries]]\nname = \"apart\"\nindependent = [\"org.{domain}.*\", \"tools.*\"]\nunresolved = \"report\"\n";
    let load = "def load(name: str) -> object:\n    return __import__(name)\n";
    let r = Repo::new(
        "no_package_imports",
        &[
            ("heki.toml", apart),
            ("org/b/x.py", "import tools.t\n"),
            ("tools/t.py", "import org.b.x\n"),
            ("tools/u.py", load),
        ],
    );
    r.edit(&[("org/a/other.py", "X = 1\n")]);
    let old = "note: 3 report(s) were there at `HEAD` and do not fail this run";
    assert!(r.passes(&[]).contains(old));
    r.edit(&[
        ("org/a/other.py", "import tools.t\n"),
        ("tools/t.py", "import org.b.x\nimport org.a.other\n"),
    ]);
    r.fails_on(
        &[],
        &["org/a/other.py:1:8: IMP201", "tools/t.py:2:8: IMP201"],
    );
}

/// A table that stands for two contracts comes before the one that is edited: what each finds in a
/// report they share is its own.
#[test]
fn a_contract_after_a_table_with_a_name_keeps_its_own_count() {
    let walls = |more: &str| {
        format!(
            "{DOMAINS}\n[[write-owners]]\nname = \"orders\"\ntargets = [\"org.orders.model.State.*\"]\nallowed-writers = [\"org.orders.store.*\"{more}]\n"
        )
    };
    let r = Repo::new(
        "domains_first",
        &[("heki.toml", &walls(", \"cli.orders._open\""))],
    );
    add_domain(&r, "billing", "billing");
    r.edit(&[
        (
            "org/orders/model.py",
            "from org.billing.model import State as Base\n\n\nclass State(Base):\n    value = 0\n    total = 0\n",
        ),
        (
            "cli/orders.py",
            "from org.orders.model import State\n\n\ndef _open(state: State) -> None:\n    state.value = 1\n\n\ndef _fill(state: State) -> None:\n    state.total = 1\n    _open(state)\n\n\ndef run(state: State) -> None:\n    _fill(state)\n",
        ),
    ])
    .commit("packages");
    r.edit(&[("README.md", "A shop.\n")]);
    r.passes(&[]);
    r.edit(&[("heki.toml", &walls(""))]);
    r.fails_on(&[], &["cli/orders.py:14:5: MUT201"]);
}

/// A run after an edit that only moves lines takes the reports of the file from the judgment an
/// earlier run kept, for the rules that judge over the whole index.
#[test]
fn a_new_violation_stays_new_in_a_kept_judgment() {
    let owners = |kind: &str, member: &str, allowed: &str| {
        format!(
            "[[{kind}]]\nname = \"wall\"\ntargets = [\"shop.order.Order.{member}\"]\n{allowed} = [\"shop.order.*\"]\nunresolved = \"report\"\n"
        )
    };
    let writes = owners("write-owners", "status", "allowed-writers");
    let reads = owners("read-owners", "status", "allowed-readers");
    let calls = owners("call-owners", "pay", "allowed-callers");
    let mirror = "[[walk-mirrors]]\nname = \"wall\"\nhome = \"shop.order.total\"\nmirrors = [\"shop.admin.run\"]\n";
    let effect = "[[effect-boundaries]]\nname = \"wall\"\nscopes = [\"shop.admin\"]\nforbid-reads = [\"shop.order.Order.status\"]\n";
    let import = "[[import-boundaries]]\nname = \"wall\"\nimporters = [\"shop.admin\"]\nforbid-imports = [\"shop.web\"]\n";
    let order = "\
class Order:
    def __init__(self) -> None:
        self.status = 0

    def pay(self) -> None:
        pass


def total(doc):
    return doc.get(\"a\"), doc.get(\"b\")
";
    let args = "check --since HEAD --fail-on warning --output-format concise";
    let args: Vec<&str> = args.split(' ').collect();
    for (code, settings, violation) in [
        (
            "MUT201",
            &*writes,
            "def run(order: Order):\n    order.status = 1\n",
        ),
        (
            "MUT203",
            &reads,
            "def run(order: Order):\n    return order.status\n",
        ),
        (
            "MUT204",
            &calls,
            "def run(order: Order):\n    order.pay()\n",
        ),
        ("MUT205", &writes, "def run(order):\n    order.status = 1\n"),
        (
            "MUT206",
            &reads,
            "def run(order):\n    return order.status\n",
        ),
        ("MUT207", &calls, "def run(order):\n    order.pay()\n"),
        (
            "MUT209",
            mirror,
            "def run(doc):\n    return doc.get(\"a\")\n",
        ),
        (
            "EFF112",
            "[lint]\nextend-select = [\"EFF112\"]\n",
            "def run(names: set[str]):\n    print(\", \".join(names))\n",
        ),
        (
            "EFF201",
            effect,
            "def run(order: Order):\n    return order.status\n",
        ),
        ("IMP201", import, "import shop.web\n"),
    ] {
        let r = Repo::new(
            &format!("kept_{code}"),
            &[
                ("heki.toml", settings),
                ("shop/__init__.py", ""),
                ("shop/web.py", ""),
                ("shop/order.py", order),
            ],
        );
        let cache = r.0.dir.join(".heki_cache");
        let admin = format!("from shop.order import Order\n\n\n{violation}");
        for (text, kept) in [(admin.clone(), false), (format!("{admin}# Pay.\n"), true)] {
            r.edit(&[("shop/admin.py", &text)]);
            let ((exit, stdout, _), way) = r.0.heki_incrementally(&cache, &args);
            // The way to the base is on the next line.
            let of_run = way.lines().next().unwrap();
            let took = of_run.ends_with(" 0 judgments over the whole index)");
            assert_eq!((exit, took), (1, kept), "{code}: {way}\n{stdout}");
            assert_eq!(stdout.matches(code).count(), 1, "{code}: {way}\n{stdout}");
        }
    }
}

/// Many walls around the same imports: the comparison counts what each finds and copies no report.
#[cfg(unix)]
#[test]
fn a_comparison_of_many_contracts_takes_little_memory() {
    let walls = (0..200).map(|n| {
        format!(
            "[[import-boundaries]]\nname = \"wall-{n}\"\nimporters = [\"app\"]\nforbid-imports = [\"lib*\"]\n\n"
        )
    });
    let imports: String = (0..20).map(|n| format!("import lib{n}\n")).collect();
    let r = Repo::new("many", &[("heki.toml", &walls.collect::<String>())]);
    for n in 0..20 {
        r.edit(&[(&format!("lib{n}.py"), "x = 1\n")]);
    }
    r.edit(&[("app.py", &imports)]).commit("walls");
    r.edit(&[("app.py", &format!("{imports}y = 1\n"))]);
    let heki = common::heki_exe();
    let measure = format!(
        "import os, resource, subprocess\nos.environ[\"HEKI_NO_CACHE\"] = \"true\"\nfor args in [], [\"--since\", \"HEAD\"]:\n    subprocess.run([{:?}, \"check\", *args], capture_output=True)\n    print(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)\n",
        heki.to_str().unwrap()
    );
    r.edit(&[("measure.txt", &measure)]);
    let peaks = common::run_python(&r.0.dir, "measure.txt");
    let peaks: Vec<u64> = peaks.lines().map(|peak| peak.parse().unwrap()).collect();
    let [check, since] = peaks[..] else {
        panic!("{peaks:?}");
    };
    assert!(since < 2 * check, "{since} against {check}");
}

#[test]
fn a_derived_name_is_matched_as_it_is_before_it_is_without_its_count() {
    let wall = |importers: &str| {
        format!(
            "[[import-boundaries]]\nimporters = [{importers}]\nforbid-imports = [\"shop.web.*\"]\n"
        )
    };
    let views = "\"shop.domain\"";
    let both = [wall(views), wall(&format!("{views}, \"shop.store\""))].concat();
    let r = Repo::new("exact_name", SHOP);
    r.edit(&[("heki.toml", &wall(views))]).commit("wall");
    r.edit(&[("heki.toml", &both)]);
    let stderr = r.fails_on(&[], &[IMPORT]);
    assert!(
        stderr.contains("`HEAD` has no contract `shop.domain +1`"),
        "{stderr}"
    );
    let stderr = r.passes(&["--locked-config"]);
    assert!(
        stderr.contains("The contract `shop.domain +1` this change adds is not checked"),
        "{stderr}"
    );
    // Without the first one the other is the old one, with an entry more.
    r.edit(&[("heki.toml", &wall(&format!("{views}, \"shop.store\"")))]);
    r.passes(&[]);
    // Of two that may be the old one, neither is.
    r.commit("one wall");
    let three = wall(&format!("{views}, \"shop.store\", \"shop.models\""));
    let four = wall(&format!(
        "{views}, \"shop.store\", \"shop.models\", \"shop.web.views\""
    ));
    r.edit(&[("heki.toml", &[three, four].concat())]);
    let stderr = r.fails_on(&[], &[IMPORT]);
    assert!(
        stderr.contains("`HEAD` has no contracts `shop.domain +2`, `shop.domain +3`"),
        "{stderr}"
    );
}

#[test]
fn contracts_of_two_kinds_may_have_one_name() {
    let r = Repo::new("kinds", SHOP);
    let core = |wall: &str, name: &str| wall.replace(name, "core");
    let imports = format!("{RECORDED}{}", core(NO_WEB, "domain-no-web"));
    r.edit(&[("heki.toml", &imports)]);
    r.records(&[]);
    r.commit("recorded");
    let both = format!("{imports}\n{}", core(STATUS, "order-status"));
    r.edit(&[("heki.toml", &both)]);
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(
        stderr.contains("`--update-baseline --record-contract core` records them\n"),
        "{stderr}"
    );
    assert_eq!(
        r.records(&["--record-contract", "core"]),
        [
            "recorded: shop/web/views.py::cancel MUT201 `shop.models.Order.status` (1 site(s)) of `core`"
        ]
    );
    // The import contract had entries before, so a second import is no old violation of it.
    r.edit(&[(
        "shop/domain.py",
        &format!("{DOMAIN}\n\nimport shop.web.views\n"),
    )]);
    let (code, _, stderr) = r.update(&["--record-contract", "core"]);
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn an_entry_that_names_no_contract_may_be_of_each_of_its_kind() {
    let app = "class Order:\n    status: str = \"open\"\n\n\ndef load(order, name, value) -> None:\n    setattr(order, name, value)\n";
    let wall = "baseline = \"b.toml\"\n\n[[write-owners]]\nname = \"order-status\"\ntargets = [\"app.Order.status\"]\nallowed-writers = [\"app.Order.*\"]\nunresolved = \"report\"\n";
    let r = Repo::new("unnamed", &[("app.py", app), ("heki.toml", wall)]);
    r.records(&[]);
    let recorded = r.0.read("b.toml");
    assert!(recorded.contains("target = \"*\""), "{recorded}");
    r.edit(&[("app.py", &format!("{app}    setattr(order, name, 1)\n"))]);
    let named = ["--record-contract", "order-status"];
    let (code, _, stderr) = r.update(&named);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("the baseline has entries that are or may be of `order-status` already"),
        "{stderr}"
    );
    assert_eq!(r.0.read("b.toml"), recorded);
    // An old file names a contract by its place among those of a kind.
    let r = Repo::new("positions", SHOP);
    let entries = "version = 7\nentries = [\n  { rule_code = \"IMP201\", path = \"shop/old.py\", target = \"shop.web\", contracts = [1] },\n]\n";
    r.edit(&[
        ("heki.toml", &format!("{RECORDED}{NO_WEB}")),
        ("b.toml", entries),
    ]);
    let (code, _, stderr) = r.update(&["--record-contract", "domain-no-web"]);
    assert_eq!(code, 1, "{stderr}");
}

#[test]
fn an_exact_site_in_place_of_a_heuristic_one_is_recorded_as_such() {
    let r = Repo::new("tiers", SHOP);
    let twice = format!("import shop.web\nimport shop.web\n{}", STORE);
    let wall = "[[import-boundaries]]\nname = \"store\"\nimporters = [\"shop.store\"]\nforbid-imports = [\"shop.web\"]\n";
    r.edit(&[
        ("shop/store.py", &twice),
        ("heki.toml", &format!("{RECORDED}{wall}")),
    ]);
    r.records(&[]);
    let recorded = r.0.read("b.toml");
    let named = ["--since", "HEAD", "--record-contract", "store"];
    for (heuristic, grown) in [
        ("count = 3, heuristic = 3", "2 exact site(s)"),
        ("count = 1, heuristic = 1", "1 site(s), 2 exact"),
        ("count = 1", "1 site(s)"),
    ] {
        assert!(recorded.contains("count = 2"), "{recorded}");
        r.edit(&[("b.toml", &recorded.replace("count = 2", heuristic))])
            .commit("an entry of another tier");
        assert_eq!(
            r.records(&named),
            [format!(
                "recorded: shop/store.py::<module> IMP201 `shop.web` ({grown}) of `store`"
            )]
        );
    }
}

#[test]
fn the_hint_names_the_contracts_a_baseline_may_hold_for_a_shell() {
    let r = Repo::new("hint", SHOP);
    r.edit(&[("heki.toml", RECORDED)]);
    r.records(&[]);
    r.commit("no wall");
    let never = NO_WEB.to_owned() + "baseline = \"never\"\n";
    r.edit(&[("heki.toml", &format!("{RECORDED}{never}"))]);
    let stderr = r.fails_on(&[], &[IMPORT]);
    assert!(stderr.contains("are shown too\n"), "{stderr}");
    let status = STATUS.replace("order-status", "views don't write");
    r.edit(&[("heki.toml", &format!("{RECORDED}{never}\n{status}"))]);
    let stderr = r.fails_on(&[], &[IMPORT, WRITE]);
    assert!(
        stderr.contains(
            "are shown too; `--update-baseline --record-contract 'views don'\\''t write'` records those a baseline may hold\n"
        ),
        "{stderr}"
    );
}

/// The update a note names would refuse a report that a contract of the ref has too.
#[test]
fn no_hint_names_an_update_that_is_refused() {
    let store_only = "[[write-owners]]\nname = \"old\"\ntargets = [\"shop.models.Order.status\"]\nallowed-writers = [\"shop.store.*\"]\n\n";
    let cases = [
        // One report of both, and one of each.
        (NO_WEB, NO_WEB.replace("domain-no-web", "new"), IMPORT),
        (
            store_only,
            store_only.replace("old", "new").replace("status", "*"),
            WRITE,
        ),
    ];
    for (n, (old, new, report)) in cases.iter().enumerate() {
        let r = Repo::new(&format!("refused_hint_{n}"), SHOP);
        r.edit(&[
            ("heki.toml", &format!("{RECORDED}{old}")),
            ("b.toml", "version = 8\nentries = []\n"),
        ])
        .commit("wall");
        r.edit(&[("heki.toml", &format!("{RECORDED}{old}\n{new}"))]);
        let stderr = r.fails_on(&[], &[*report]);
        assert!(stderr.contains("`HEAD` has no contract `new`"), "{stderr}");
        assert!(stderr.contains("are shown too\n"), "{stderr}");
        let (code, _, stderr) = r.update(&["--record-contract", "new"]);
        assert_eq!(code, 1, "{stderr}");
    }
}

#[test]
fn a_locked_run_names_the_contracts_of_a_new_configuration_below() {
    let r = Repo::new("below", SHOP);
    r.edit(&[("shop/heki.toml", NO_WEB)]);
    let stderr = r.passes(&["shop", "--locked-config"]);
    assert!(
        stderr.contains("what this change does to `shop/heki.toml` counts once it is merged. The contract `domain-no-web` this change adds is not checked"),
        "{stderr}"
    );
}

/// A link of the repository to another directory edits the settings files that are read there.
#[cfg(unix)]
#[test]
fn a_link_that_leads_elsewhere_edits_the_settings_behind_it() {
    use std::os::unix::fs::symlink;
    let r = Repo::new("retargeted", SHOP);
    r.edit(&[
        ("heki.toml", "include = [\"walls/shop.toml\"]\n"),
        ("wide/shop.toml", WIDE),
        ("narrow/shop.toml", STATUS),
    ]);
    let link = r.0.dir.join("walls");
    symlink("wide", &link).unwrap();
    r.commit("walls");
    std::fs::remove_file(&link).unwrap();
    symlink("narrow", &link).unwrap();
    let stderr = r.fails_on(&[], &[WRITE]);
    assert!(stderr.contains("note: this change edits `"), "{stderr}");
    r.passes(&["--locked-config"]);
}

/// The ref has no text of it, and the change does not edit it.
#[test]
fn a_settings_file_git_ignores_is_the_one_of_the_run() {
    let r = Repo::new("ignored", SHOP);
    r.edit(&[
        ("heki.toml", "include = [\"walls.toml\"]\n"),
        ("walls.toml", STATUS),
        (".gitignore", "walls.toml\n"),
    ])
    .commit("walls");
    r.edit(&[("README.md", "A shop.\n")]);
    r.passes(&[]);
    r.passes(&["--locked-config"]);
    // The ref ignored it, so it is no part of the change once Git lists it.
    r.edit(&[(".gitignore", "")]);
    r.passes(&["--locked-config"]);
    // Beside it, the settings the ref has are those of the ref.
    r.edit(&[("heki.toml", "")]);
    r.passes(&["--locked-config"]);
    r.edit(&[("shop/web/admin.py", ADMIN)]);
    r.fails_on(&["--locked-config"], &["shop/web/admin.py:5:5: MUT201"]);
}

/// The run reads a pipe, and nothing it says about the change needs it again.
/// Nothing can be compared with it, which leaves the other files to `--deny-wall-changes`.
#[cfg(unix)]
#[test]
fn a_configuration_from_a_pipe_is_read_once() {
    let r = Repo::new("pipe", SHOP);
    r.edit(&[(".hekiignore", "")]).commit("ignore file");
    r.edit(&[(".hekiignore", "scratch/\n")]);
    let pipe = fifo(&fresh_dir("since_contracts_pipe").join("heki.fifo"));
    let config = pipe.to_str().unwrap();
    let refused = "error: this change edits what the ignore file `.hekiignore` leaves out";
    for (option, errors) in [
        ("--locked-config", 0),
        ("--no-cache", 0),
        ("--deny-wall-changes", 1),
    ] {
        let args = ["check", "--since", "HEAD", "--config", config, option];
        let (code, stdout, stderr) = from_fifo(&r.0.dir, &args, &pipe, STATUS);
        assert_eq!(code, i32::from(errors > 0), "{stdout}{stderr}");
        assert!(stderr.contains("`.hekiignore`"), "{stderr}");
        assert_eq!(stderr.matches("error: ").count(), errors, "{stderr}");
        assert_eq!(stderr.matches(refused).count(), errors, "{stderr}");
    }
}
