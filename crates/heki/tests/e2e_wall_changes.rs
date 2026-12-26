//! `heki check --since <ref> --deny-wall-changes` fails on each edit of what checks the project:
//! a contract, a setting, the baseline, an ignore file, the summary snapshot. A contract the
//! change adds passes, with the baseline entries `--record-contract` writes for it.

mod common;

use common::Project;
#[cfg(unix)]
use common::{fifo, from_fifo};
use std::process::Command;

/// A Git repository with a project, whose last commit is what `--since` compares with.
struct Repo(Project);

impl Repo {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let r = Self(Project::new(&format!("wall_changes_{name}")));
        r.git(&["init", "-q", "-b", "main"]);
        r.edit(SHOP).edit(files).commit("base");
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

    /// The project as the last commit has it.
    fn restore(&self) {
        self.git(&["reset", "-q", "--hard"]);
        self.git(&["clean", "-qfd"]);
    }

    fn denied(&self, args: &[&str]) -> (i32, String, String) {
        let since = ["check", "--since", "HEAD", "--deny-wall-changes"];
        let format = ["--output-format", "concise"];
        self.0.heki(&[&since[..], &format, args].concat())
    }

    /// The run with `args` fails on the wall changes `edits`, in this order, and on no report.
    /// Restores the project.
    #[track_caller]
    fn refuses_with(&self, args: &[&str], edits: &[&str]) {
        let (code, stdout, stderr) = self.denied(args);
        assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
        let errors: Vec<&str> = (stderr.lines())
            .filter_map(|line| line.split_once("error: "))
            .map(|(_, message)| message)
            .collect();
        assert_eq!(errors, edits, "{stderr}");
        self.restore();
    }

    #[track_caller]
    fn refuses(&self, edits: &[&str]) {
        self.refuses_with(&[], edits);
    }

    /// The run with `args` passes. Restores the project.
    #[track_caller]
    fn passes_with(&self, args: &[&str]) {
        let (code, stdout, stderr) = self.denied(args);
        assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
        assert!(!stderr.contains("error: "), "{stderr}");
        self.restore();
    }

    #[track_caller]
    fn passes(&self) {
        self.passes_with(&[]);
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

/// A shop whose view changes the status of an order, and whose domain imports the view.
const SHOP: &[(&str, &str)] = &[
    ("shop/__init__.py", ""),
    (
        "shop/models.py",
        "class Order:\n    status: str = \"open\"\n    total: int = 0\n",
    ),
    (
        "shop/store.py",
        "from shop.models import Order\n\n\ndef pay(order: Order) -> None:\n    order.status = \"paid\"\n",
    ),
    (
        "shop/domain.py",
        "from shop.web.views import cancel\n\n\ndef close(order) -> None:\n    cancel(order)\n",
    ),
    ("shop/web/__init__.py", ""),
    ("shop/web/views.py", VIEWS),
];

const VIEWS: &str = "\
from shop.models import Order


def cancel(order: Order) -> None:
    order.status = \"cancelled\"
";

/// A second view that changes the status.
const ADMIN: &str = "\
from shop.models import Order


def reopen(order: Order) -> None:
    order.status = \"open\"
";

const STATUS: &str = "\
[[write-owners]]
name = \"order-status\"
targets = [\"shop.models.Order.status\"]
allowed-writers = [\"shop.store.*\", \"shop.web.*\"]
";

const TOTAL: &str = "\
[[write-owners]]
name = \"order-total\"
targets = [\"shop.models.Order.total\"]
allowed-writers = [\"shop.store.*\"]
";

/// A wall the views break.
const STORE_ONLY: &str = "\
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

/// Code `--fix` rewrites.
const GROWS: &str = "\
def grow(items):
    out = []
    for i in items:
        out = out + [i]
    return out
";

const RECORDED: &str = "baseline = \"b.toml\"\n\n";

#[test]
fn an_edited_or_removed_contract_is_refused() {
    let both = format!("{STATUS}\n{TOTAL}");
    let r = Repo::new("contracts", &[("heki.toml", &both)]);
    let edits_status = |keys: &str| {
        format!(
            "this change edits the write-owners contract `order-status` ({keys}), which `HEAD` checks"
        )
    };
    let removes = |name: &str| {
        format!("this change removes the write-owners contract `{name}`, which `HEAD` checks")
    };

    let wider = STATUS.replace("\"shop.web.*\"", "\"shop.*\"");
    r.edit(&[("heki.toml", &format!("{TOTAL}\n{wider}"))]);
    let (_, stdout, _) = r.0.heki(&[
        "check",
        "--since",
        "HEAD",
        "--deny-wall-changes",
        "--output-format=github",
    ]);
    assert!(
        stdout.starts_with("::error file=heki.toml,line=6,"),
        "{stdout}"
    );
    r.refuses(&[&edits_status("`allowed-writers`")]);
    // The defaults of a kind are part of each of its contracts.
    let defaults = "[write-owners-defaults]\nunresolved = \"report\"\n\n";
    r.edit(&[("heki.toml", &format!("{defaults}{both}"))]);
    r.refuses(&[
        &edits_status("`unresolved`"),
        &edits_status("`unresolved`").replace("order-status", "order-total"),
    ]);
    // An edit that tightens the wall: a person says which one does.
    r.edit(&[("heki.toml", &both.replace(", \"shop.web.*\"", ""))]);
    let (code, stdout, stderr) = r.denied(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stdout.starts_with("shop/web/views.py:5:5: MUT201"),
        "{stdout}"
    );
    assert!(
        stderr.contains(&edits_status("`allowed-writers`")),
        "{stderr}"
    );
    r.restore();

    r.edit(&[("heki.toml", STATUS)]);
    r.refuses(&[&removes("order-total")]);
    // Another name is another contract.
    r.edit(&[("heki.toml", &both.replace("order-total", "totals"))]);
    r.refuses(&[&removes("order-total")]);
    // Without a contract and without a changed Python file nothing else is left to check.
    r.edit(&[("heki.toml", "")]);
    r.refuses(&[&removes("order-status"), &removes("order-total")]);
    std::fs::remove_file(r.0.dir.join("heki.toml")).unwrap();
    r.refuses(&[&removes("order-status"), &removes("order-total")]);
}

/// The reason of a contract is part of it, as its message is.
#[test]
fn an_edit_of_what_a_contract_says_of_itself_is_refused() {
    for key in ["message", "rationale"] {
        let says = |text: &str| format!("{STATUS}{key} = \"{text}\"\n");
        let r = Repo::new(&format!("says_{key}"), &[("heki.toml", &says("One flow."))]);
        r.edit(&[("heki.toml", &says("Any flow."))]);
        r.refuses(&[&format!(
            "this change edits the write-owners contract `order-status` (`{key}`), which `HEAD` checks"
        )]);
    }
}

/// The lock a contract names is what it checks: another one, or none, is an edit.
#[test]
fn an_edited_or_removed_lock_is_refused() {
    let models = "import threading\n\nLOCK = threading.Lock()\nOTHER = threading.Lock()\n\n\nclass Order:\n    status: str = \"open\"\n    total: int = 0\n";
    let locked = TOTAL.replace(
        "allowed-writers = [\"shop.store.*\"]",
        "guarded-by = \"shop.models.LOCK\"",
    );
    let r = Repo::new(
        "locks",
        &[("heki.toml", &locked), ("shop/models.py", models)],
    );
    for now in [
        locked.replace("models.LOCK", "models.OTHER"),
        locked.replace("guarded-by", "# guarded-by"),
    ] {
        r.edit(&[("heki.toml", &now)]);
        r.refuses(&[
            "this change edits the write-owners contract `order-total` (`guarded-by`), which `HEAD` checks",
        ]);
    }
}

#[test]
fn one_of_two_contracts_with_one_name_is_no_cover_for_the_other() {
    let twice = format!("{STATUS}\n{}", TOTAL.replace("order-total", "order-status"));
    let r = Repo::new("twice", &[("heki.toml", &twice)]);
    r.edit(&[("heki.toml", STATUS)]);
    r.refuses(&[
        "this change removes the write-owners contract `order-status`, which `HEAD` checks",
    ]);
    let swapped = format!("{}\n{STATUS}", TOTAL.replace("order-total", "order-status"));
    r.edit(&[("heki.toml", &swapped)]);
    r.passes();
}

#[test]
fn a_contract_that_is_added_moved_or_written_otherwise_passes() {
    let r = Repo::new("moved", &[("heki.toml", STATUS)]);
    r.edit(&[("heki.toml", &format!("{TOTAL}\n{STATUS}"))]);
    r.passes();
    r.edit(&[
        ("heki.toml", "include = [\"walls.toml\"]\n"),
        ("walls.toml", STATUS),
    ]);
    r.passes();
    r.edit(&[(
        "heki.toml",
        &STATUS.replace(
            "[\"shop.store.*\", \"shop.web.*\"]",
            "[\n  # Both views.\n  \"shop.web.*\",\n  \"shop.store.*\",\n]",
        ),
    )]);
    r.passes();
    std::fs::remove_file(r.0.dir.join("heki.toml")).unwrap();
    let table = STATUS.replace("[[", "[[tool.heki.");
    r.edit(&[(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\nversion = \"2\"\ndependencies = [\"attrs\"]\n\n{table}"),
    )]);
    r.passes();
    // The order of layers is what they say.
    let layers =
        |layers: &str| format!("[[import-boundaries]]\nname = \"layers\"\nlayers = [{layers}]\n");
    r.edit(&[("heki.toml", &layers("\"shop.web.*\", \"shop.models\""))])
        .commit("layers");
    r.edit(&[("heki.toml", &layers("\"shop.models\", \"shop.web.*\""))]);
    let (code, _, stderr) = r.denied(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("edits the import-boundaries contract `layers` (`layers`)"),
        "{stderr}"
    );
}

#[test]
fn every_other_setting_is_refused_by_its_key() {
    let project = "[project]\nname = \"shop\"\nversion = \"1\"\nrequires-python = \">=3.12\"\n";
    let ruff = "\n[tool.ruff]\nextend-exclude = [\"generated\"]\n";
    let r = Repo::new(
        "settings",
        &[("heki.toml", STATUS), ("pyproject.toml", project)],
    );
    let setting = |key: &str| format!("this change edits the setting `{key}` of `HEAD`");
    for (text, key) in [
        ("exclude = [\"shop/web\"]\n", "exclude"),
        ("extend-exclude = [\"shop/web\"]\n", "extend-exclude"),
        ("[lint]\nignore = [\"MUT201\"]\n", "lint.ignore"),
        (
            "[lint]\ninline-suppressions = \"allow\"\n",
            "lint.inline-suppressions",
        ),
        ("[lint.severity]\nMUT201 = \"warning\"\n", "lint.severity"),
        (
            "[lint.per-file-ignores]\n\"shop/web/*\" = [\"MUT201\"]\n",
            "lint.per-file-ignores",
        ),
    ] {
        let (top, table) = if text.starts_with('[') {
            (STATUS, text)
        } else {
            (text, STATUS)
        };
        r.edit(&[("heki.toml", &format!("{top}\n{table}"))]);
        r.refuses(&[&setting(key)]);
    }
    // Settings of other tools that heki reads.
    r.edit(&[("pyproject.toml", &project.replace("3.12", "3.13"))]);
    r.refuses(&[&setting("project.requires-python")]);
    r.edit(&[("pyproject.toml", &format!("{project}{ruff}"))]);
    r.refuses(&[&setting("extend-exclude")]);
    r.edit(&[("pytest.ini", "[pytest]\npython_files = shop/web/*.py\n")]);
    let tests = "this change edits which files the pytest settings of `HEAD` name as tests";
    r.refuses(&[tests]);
    // What the metadata says about the names of modules and the files that are shipped.
    let with = |table: &str| format!("{project}\n{table}\n");
    let ships = "this change edits which files a build of `HEAD` ships";
    let takes_in = "this change edits which directories the workspace of `HEAD` takes in";
    for (text, edit) in [
        (
            project.replace("\"shop\"", "\"store\""),
            &*setting("project.name"),
        ),
        (
            with("[tool.uv.workspace]\nmembers = [\"packages/*\"]"),
            takes_in,
        ),
        (with("[tool.setuptools]\npy-modules = [\"run\"]"), ships),
        (with("[build-system]\nbuild-backend = \"own\""), ships),
    ] {
        r.edit(&[("pyproject.toml", &text)]);
        r.refuses(&[edit]);
    }
    // Where setuptools takes a module from decides which file of the name it ships.
    let from = |dir: &str| {
        let settings =
            "[tool.setuptools]\npy-modules = [\"run\"]\npackage-dir = { \"\" = \"DIR\" }";
        with(&settings.replace("DIR", dir))
    };
    r.edit(&[("pyproject.toml", &from("src"))]).commit("ship");
    r.edit(&[("pyproject.toml", &from("."))]);
    r.refuses(&[ships]);
    // The rest of the project's metadata checks nothing.
    r.edit(&[("pyproject.toml", project)]).commit("plain");
    let bumped = project.replace("\"1\"", "\"2\"") + "dependencies = [\"attrs\"]\n";
    r.edit(&[("pyproject.toml", &bumped)]);
    r.passes();
    // A rule the command line selects is no edit, and what `--since` itself sets is none.
    r.edit(&[("shop/new.py", "x = 1\n")]);
    r.passes_with(&["--select", "MUT"]);
    r.edit(&[("heki.toml", &format!("{STATUS}\n[lint]\n"))]);
    r.passes();
    // One that `--since` takes for unset goes for the runs without it too.
    let report = format!("{STATUS}\n[lint]\ninline-suppressions = \"report\"\n");
    r.edit(&[("heki.toml", &report)]).commit("report");
    r.edit(&[("heki.toml", STATUS)]);
    r.refuses(&[&setting("lint.inline-suppressions")]);
    // What `testpaths` say counts, not whether they find anything today.
    let starts_at =
        |path: &str| format!("[pytest]\npython_files = check_*.py\ntestpaths = {path}\n");
    r.edit(&[("pytest.ini", &starts_at("suite_a"))])
        .commit("suite");
    r.edit(&[("pytest.ini", &starts_at("suite_b"))]);
    r.refuses(&[tests]);
    r.edit(&[("suite_a/check_db.py", "")]);
    r.passes();
}

#[test]
fn the_order_of_a_list_counts_where_it_says_something() {
    let excludes = |first: &str, second: &str| {
        let pair = |importer: &str| {
            format!("{{ importer = \"shop.{importer}\", imported = \"shop.web.views\" }}")
        };
        format!("{NO_WEB}exclude = [{}, {}]\n", pair(first), pair(second))
    };
    let r = Repo::new("order", &[("heki.toml", &excludes("domain", "store"))]);
    r.edit(&[("heki.toml", &excludes("store", "domain"))]);
    r.passes();
    r.edit(&[("heki.toml", &excludes("store", "models"))]);
    let (code, _, stderr) = r.denied(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("edits the import-boundaries contract `domain-no-web` (`exclude`)"),
        "{stderr}"
    );
}

/// The rules a pattern of `per-file-ignores` turns off are the same in any order.
#[test]
fn the_rules_of_a_per_file_ignore_have_no_order() {
    let ignores =
        |rules: &str| format!("{STATUS}\n[lint.per-file-ignores]\n\"shop/web/*\" = [{rules}]\n");
    let r = Repo::new(
        "per_file",
        &[("heki.toml", &ignores("\"MUT201\", \"MUT202\""))],
    );
    r.edit(&[("heki.toml", &ignores("\"MUT202\", \"MUT201\""))]);
    r.passes();
    r.edit(&[("heki.toml", &ignores("\"MUT202\", \"MUT201\", \"IMP201\""))]);
    r.refuses(&["this change edits the setting `lint.per-file-ignores` of `HEAD`"]);
}

/// A contract is compared with those of its name, so their number costs next to nothing.
#[test]
fn thousands_of_contracts_are_compared_by_name() {
    let walls = (0..8000).map(|n| {
        format!(
            "[[call-owners]]\nname = \"wall-{n}\"\ntargets = [\"shop.store.pay\"]\nallowed-callers = [\"shop.*\"]\n\n"
        )
    });
    let r = Repo::new("thousands", &[("heki.toml", &walls.collect::<String>())]);
    r.edit(&[("README.md", "A shop.\n")]);
    let timed = |args: &[&str]| {
        let started = std::time::Instant::now();
        let (code, _, stderr) = r.0.heki(&[&["check", "--since", "HEAD"], args].concat());
        ((code, stderr), started.elapsed())
    };
    let (_, compared) = common::least_time(|| timed(&[]));
    let limit = 4 * compared;
    let ((code, stderr), denied) =
        common::least_time_below(limit, || timed(&["--deny-wall-changes"]));
    assert_eq!(code, 0, "{stderr}");
    assert!(denied < limit, "{denied:?} against {compared:?}");
}

/// Of two entries for one function the later one counts.
#[test]
fn an_entry_of_the_ecosystem_that_moves_is_refused() {
    let entry = |excluded: bool| {
        format!("[[ecosystem]]\nsymbol = \"time.sleep\"\nexcluded = {excluded}\n\n")
    };
    let r = Repo::new(
        "ecosystem",
        &[("heki.toml", &[entry(true), entry(false)].concat())],
    );
    r.edit(&[("heki.toml", &[entry(false), entry(true)].concat())]);
    r.refuses(&["this change edits the setting `ecosystem` of `HEAD`"]);
}

/// Each settings file is compared where Git has it, and taken as the run has it elsewhere.
#[test]
fn a_file_that_git_ignores_leaves_the_others_to_compare() {
    let include = "include = [\"walls.toml\"]\n";
    let r = Repo::new(
        "ignored_main",
        &[
            (".gitignore", "heki.toml\n"),
            ("heki.toml", include),
            ("walls.toml", &format!("{STATUS}\n{TOTAL}")),
        ],
    );
    r.edit(&[("walls.toml", STATUS)]);
    r.refuses(&[
        "this change removes the write-owners contract `order-total`, which `HEAD` checks",
    ]);
    let r = Repo::new(
        "ignored_include",
        &[
            (".gitignore", "walls.toml\n"),
            ("heki.toml", include),
            ("walls.toml", STATUS),
        ],
    );
    r.edit(&[("README.md", "A shop.\n")]);
    r.passes();
    r.edit(&[(".gitignore", "")]);
    r.passes();
    r.edit(&[("heki.toml", "")]);
    r.refuses(&[
        "this change removes the write-owners contract `order-status`, which `HEAD` checks",
    ]);
}

#[test]
fn the_file_the_command_line_names_is_compared() {
    let r = Repo::new("named", &[("ci.toml", STATUS), ("heki.toml", TOTAL)]);
    let named = ["--config", "ci.toml"];
    r.edit(&[("ci.toml", TOTAL)]);
    r.refuses_with(
        &named,
        &["this change removes the write-owners contract `order-status`, which `HEAD` checks"],
    );
    r.edit(&[("heki.toml", STATUS)]);
    r.passes_with(&named);
    // One outside the repository is part of no change of it.
    let outside = common::fresh_dir("wall_changes_outside").join("ci.toml");
    std::fs::write(&outside, STATUS).unwrap();
    r.edit(&[("heki.toml", STATUS)]);
    r.passes_with(&["--config", outside.to_str().unwrap()]);
}

#[test]
fn a_configuration_of_the_ref_that_cannot_be_read_is_refused() {
    let nothing = STATUS.replace("\"shop.models.Order.status\"", "");
    let lists_nothing =
        "(`targets` of write-owners `order-status` lists nothing, so the contract checks nothing)";
    for (config, cause) in [
        (
            "[[write-owners]\n",
            "(the configuration file is not valid TOML",
        ),
        (&nothing, lists_nothing),
    ] {
        let r = Repo::new("unreadable", &[("heki.toml", config)]);
        r.edit(&[("heki.toml", STATUS)]);
        let (code, _, stderr) = r.denied(&[]);
        assert_eq!(code, 1, "{stderr}");
        let error = format!("error: heki could not read the configuration of `HEAD` {cause}");
        assert!(stderr.contains(&error), "{stderr}");
        // The change that repairs the configuration fails too, so the error says how it is checked.
        assert!(
            stderr.contains("), so it cannot tell what this change edits; if the change repairs that configuration, check it without `--deny-wall-changes`\n"),
            "{stderr}"
        );
    }
}

/// A change that leaves the run nothing to check still says what it did.
#[test]
fn an_edit_that_leaves_no_file_is_refused() {
    let r = Repo::new("no_files", &[]);
    r.edit(&[("heki.toml", "exclude = [\"*\"]\n")]);
    r.refuses(&["this change edits the setting `exclude` of `HEAD`"]);
    r.edit(&[(".hekiignore", "*\n")]);
    r.refuses(&["this change edits what the ignore file `.hekiignore` leaves out (`*`)"]);
}

#[test]
fn a_baseline_entry_that_is_added_or_grows_is_refused() {
    let walls = format!("{RECORDED}{STORE_ONLY}");
    let r = Repo::new("baseline", &[("heki.toml", &walls)]);
    r.records(&[]);
    r.commit("recorded");
    let recorded = r.0.read("b.toml");
    let update = |r: &Repo| {
        std::fs::remove_file(r.0.dir.join("b.toml")).unwrap();
        r.records(&[]);
    };
    r.edit(&[("shop/web/admin.py", ADMIN)]);
    update(&r);
    r.refuses(&[
        "this change adds the baseline entry shop/web/admin.py::reopen MUT201 `shop.models.Order.status`",
    ]);
    r.edit(&[(
        "shop/web/views.py",
        &format!("{VIEWS}    order.status = \"gone\"\n"),
    )]);
    update(&r);
    r.refuses(&[
        "this change lets the baseline entry shop/web/views.py::cancel MUT201 `shop.models.Order.status` allow 2 site(s), where `HEAD` allows 1",
    ]);
    // The entry of a file that moves goes with it.
    r.git(&["mv", "shop/web/views.py", "shop/web/orders.py"]);
    r.edit(&[
        ("b.toml", &recorded.replace("web/views.py", "web/orders.py")),
        (
            "shop/domain.py",
            "from shop.web.orders import cancel\n\n\ndef close(order) -> None:\n    cancel(order)\n",
        ),
    ]);
    r.passes();
    // An entry less, and no baseline at all, hold nothing the base did not.
    r.edit(&[(
        "shop/web/views.py",
        "def cancel(order) -> None:\n    pass\n",
    )]);
    r.records(&[]);
    assert_ne!(r.0.read("b.toml"), recorded);
    r.passes();
    std::fs::remove_file(r.0.dir.join("b.toml")).unwrap();
    let (_, _, stderr) = r.denied(&[]);
    assert!(!stderr.contains("the baseline entry"), "{stderr}");
    r.restore();
    // One the change writes in a project that had none.
    r.git(&["rm", "-q", "b.toml"]);
    r.git(&["commit", "-q", "-m", "no baseline"]);
    r.edit(&[("b.toml", &recorded)]);
    r.refuses(&[
        "this change adds the baseline entry shop/web/views.py::cancel MUT201 `shop.models.Order.status`",
    ]);
}

/// The code of a write heki cannot place is another one than that of a write it can.
#[test]
fn an_entry_of_another_rule_is_an_added_one() {
    let r = Repo::new("rule", &[("heki.toml", &format!("{RECORDED}{STORE_ONLY}"))]);
    r.records(&[]);
    r.commit("recorded");
    let entry = r.0.read("b.toml");
    let entry = entry.replace("MUT201", "MUT205");
    r.edit(&[(
        "b.toml",
        &entry.replace("shop.models.Order.status", "status"),
    )]);
    let (code, _, stderr) = r.denied(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "this change adds the baseline entry shop/web/views.py::cancel MUT205 `status`"
        ),
        "{stderr}"
    );
}

#[test]
fn an_entry_goes_with_the_names_a_rename_gives() {
    let notes = "# One line of many.\n".repeat(20);
    let app = format!("{notes}def load():\n    return 1\n\n\ndef run():\n    return load()\n");
    let wall = "[[call-owners]]\nname = \"loads\"\ntargets = [\"*.load\"]\nallowed-callers = [\"jobs.*\"]\n";
    let r = Repo::new(
        "renamed",
        &[
            ("app.py", &app),
            ("heki.toml", &format!("{RECORDED}{wall}")),
        ],
    );
    r.records(&[]);
    r.commit("recorded");
    let recorded = r.0.read("b.toml");
    assert!(recorded.contains("\"app.load\""), "{recorded}");
    let moved = recorded
        .replace("app.py", "main.py")
        .replace("app.load", "main.load");
    let renames = |entries: &str| {
        r.git(&["mv", "app.py", "main.py"]);
        r.edit(&[("b.toml", entries)]);
    };
    renames(&moved);
    r.passes();
    renames(&moved);
    r.edit(&[("main.py", &format!("{app}\n\n{GROWS}"))]);
    let (code, stdout, stderr) = r.denied(&["--fix"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(stderr.contains("Fixed 1 issue(s)"), "{stderr}");
    r.restore();
    renames(
        &moved
            .replace("}", ", count = 2, heuristic = 2 }")
            .replace(", heuristic = 1", ""),
    );
    r.refuses(&[
        "this change lets the baseline entry main.py::run MUT204 `main.load` allow 2 site(s), where `HEAD` allows 1",
    ]);
    // The entry stays where it was, and another one is there for the new name.
    let both = moved.replace(
        "entries = [\n",
        &format!("entries = [\n{}\n", entry_of(&recorded)),
    );
    renames(&both);
    r.refuses(&["this change adds the baseline entry main.py::run MUT204 `main.load`"]);
}

/// The first entry of the baseline `text`.
fn entry_of(text: &str) -> &str {
    let entry = text.lines().find(|line| line.contains("rule_code"));
    entry.expect("an entry")
}

/// An entry of a cycle lists its modules, and one of fewer of them is no new one.
#[test]
fn a_cycle_that_loses_a_module_keeps_its_entry() {
    let import = |module: &str| format!("import {module}\n");
    let r = Repo::new(
        "cycle",
        &[
            ("heki.toml", RECORDED),
            ("a.py", &format!("{}{}", import("b"), import("c"))),
            ("b.py", &import("a")),
            ("c.py", &import("a")),
        ],
    );
    r.records(&["--select", "IMP101"]);
    r.commit("recorded");
    let recorded = r.0.read("b.toml");
    assert!(recorded.contains("\"a, b, c\""), "{recorded}");
    r.edit(&[("b.toml", &recorded.replace("a, b, c", "a, b"))]);
    r.edit(&[("a.py", &import("b"))]);
    r.passes_with(&["--select", "IMP101"]);
    r.edit(&[("b.toml", &recorded.replace("a, b, c", "a, b, c, d"))]);
    r.refuses_with(
        &["--select", "IMP101"],
        &["this change adds the baseline entry IMP101 `a, b, c, d`"],
    );
}

/// An older version counts by function, so the same entry allows more.
#[test]
fn a_baseline_of_an_older_version_is_refused() {
    let entries = |version: u32| {
        format!(
            "version = {version}\n\n[[entries]]\nrule_code = \"MUT201\"\npath = \"shop/web/views.py\"\nqualname = \"cancel\"\ntarget = \"shop.models.Order.status\"\ncount = 1\n"
        )
    };
    let walls = format!("{RECORDED}{STORE_ONLY}");
    let files = [("heki.toml", &*walls), ("b.toml", &entries(4))];
    let r = Repo::new("version", &files);
    // The version heki gives a file of version 4 that has no group left.
    r.edit(&[("b.toml", &entries(3))]);
    r.passes();
    r.edit(&[("b.toml", &entries(1))]);
    r.refuses(&["this change takes the baseline back from version 4 to version 1, whose entries may allow more"]);
}

#[test]
fn a_baseline_of_the_ref_that_cannot_be_read_is_refused() {
    let walls = format!("{RECORDED}{STATUS}");
    let r = Repo::new(
        "bad_baseline",
        &[("heki.toml", &walls), ("b.toml", "entries = [\n")],
    );
    r.edit(&[("b.toml", "version = 8\nentries = []\n")]);
    let (code, _, stderr) = r.denied(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("error: heki could not read the baseline of `HEAD` ("),
        "{stderr}"
    );
}

#[test]
fn three_contracts_added_at_once_pass_with_the_entries_they_record() {
    let r = Repo::new(
        "three",
        &[
            ("heki.toml", RECORDED),
            ("b.toml", "version = 8\nentries = []\n"),
        ],
    );
    let walls = format!("{RECORDED}{STORE_ONLY}\n{TOTAL}\n{NO_WEB}");
    r.edit(&[("heki.toml", &walls)]);
    let names = ["order-status", "order-total", "domain-no-web"];
    let options: Vec<&str> = names
        .iter()
        .flat_map(|name| ["--record-contract", name])
        .collect();
    assert_eq!(
        r.records(&options),
        [
            "recorded: shop/domain.py::<module> IMP201 `shop.web.views.cancel` (1 site(s)) of `domain-no-web`",
            "recorded: shop/web/views.py::cancel MUT201 `shop.models.Order.status` (1 site(s)) of `order-status`",
        ]
    );
    let (code, stdout, stderr) = r.denied(&[]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    // Recording them again is no change.
    let before = r.0.read("b.toml");
    assert_eq!(r.records(&options), [""; 0]);
    assert_eq!(r.0.read("b.toml"), before);
    // The same entries under a contract the ref has are no longer those of an added one.
    r.commit("walls");
    r.edit(&[("b.toml", "version = 8\nentries = []\n")]);
    r.commit("fewer entries");
    r.edit(&[("b.toml", &before)]);
    r.refuses(&[
        "this change adds the baseline entry shop/domain.py::<module> IMP201 `shop.web.views.cancel`",
        "this change adds the baseline entry shop/web/views.py::cancel MUT201 `shop.models.Order.status`",
    ]);
}

/// A table with a name is one contract: a package that comes gives it no edit, and an edit is told
/// once, whatever packages there are.
#[test]
fn a_table_with_a_name_is_compared_as_it_is_written() {
    let domains = "[[write-owners]]\nname = \"domain-state\"\ntargets = [\"org.{domain}.model.State.*\"]\nallowed-writers = [\"org.{domain}.store.*\"]\n";
    let state = "class State:\n    value = 0\n";
    let run = |name: &str| {
        format!(
            "from org.{name}.model import State\n\n\ndef run(state: State) -> None:\n    state.value = 1\n"
        )
    };
    let empty = "version = 8\nentries = []\n";
    let r = Repo::new(
        "domains",
        &[
            ("heki.toml", &format!("{RECORDED}{STATUS}")),
            ("b.toml", empty),
            ("org/billing/model.py", state),
            ("org/orders/model.py", state),
            ("cli/orders.py", &run("orders")),
            ("cli/any.py", "def run(state):\n    state.value = 1\n"),
        ],
    );
    // The table and the entries of its contracts are added together.
    r.edit(&[("heki.toml", &format!("{RECORDED}{STATUS}\n{domains}"))]);
    let recorded = r.records(&["--record-contract", "domain-state"]);
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    let (code, _, stderr) = r.denied(&[]);
    assert_eq!(code, 0, "{stderr}");
    r.commit("one contract for each package");

    let before = r.0.read("heki.toml");
    r.edit(&[("org/stock/model.py", state), ("README.md", "A shop.\n")]);
    r.passes();
    r.edit(&[(
        "heki.toml",
        &before.replace("{domain}.store.*", "{domain}.*"),
    )]);
    r.refuses(&["this change edits the write-owners contract `domain-state` (`allowed-writers`), which `HEAD` checks"]);
    r.edit(&[("heki.toml", &format!("{RECORDED}{STATUS}"))]);
    r.refuses(&[
        "this change removes the write-owners contract `domain-state`, which `HEAD` checks",
    ]);
    // The contract of a new package is one of the table, which the ref has.
    r.edit(&[
        ("org/stock/model.py", state),
        ("cli/stock.py", &run("stock")),
    ]);
    let entry = |name: &str| {
        format!(
            "  {{ rule_code = \"MUT201\", path = \"cli/{name}.py\", qualname = \"run\", target = \"org.{name}.model.State.value\", count = 1, heuristic = 1, contracts = [\"domain-state\"] }},\n"
        )
    };
    let both = [entry("orders"), entry("stock")].concat();
    r.edit(&[("b.toml", &format!("version = 8\nentries = [\n{both}]\n"))]);
    r.refuses(&["this change adds the baseline entry cli/stock.py::run MUT201 `org.stock.model.State.value`"]);
}

/// An entry says of which contracts it is, and the reports of the run say whether that is so.
#[test]
fn an_entry_is_of_an_added_contract_only_as_the_run_finds_it() {
    let empty = "version = 8\nentries = []\n";
    let r = Repo::new(
        "entry_word",
        &[
            ("heki.toml", &format!("{RECORDED}{STORE_ONLY}")),
            ("b.toml", empty),
        ],
    );
    let entry = |function: &str, target: &str, sites: u32| {
        format!(
            "  {{ rule_code = \"MUT201\", path = \"shop/web/admin.py\", qualname = \"{function}\", target = \"shop.models.Order.{target}\", count = {sites}, heuristic = {sites}, contracts = [\"order-total\"] }},\n"
        )
    };
    let adds = |entries: &str| {
        let views = format!("{ADMIN}\n\ndef free(order: Order) -> None:\n    order.total = 0\n");
        r.edit(&[
            ("heki.toml", &format!("{RECORDED}{STORE_ONLY}\n{TOTAL}")),
            ("shop/web/admin.py", &views),
            ("b.toml", &format!("version = 8\nentries = [\n{entries}]\n")),
        ]);
    };
    adds(&entry("free", "total", 1));
    let (_, stdout, stderr) = r.denied(&[]);
    assert!(
        stdout.starts_with("shop/web/admin.py:5:5: MUT201"),
        "{stdout}"
    );
    assert!(!stderr.contains("the baseline entry"), "{stderr}");
    // The status has another contract, one site has no second one, and no code has the last.
    adds(
        &[
            entry("free", "total", 2),
            entry("gone", "total", 1),
            entry("reopen", "status", 1),
        ]
        .concat(),
    );
    r.refuses(&[
        "this change adds the baseline entry shop/web/admin.py::free MUT201 `shop.models.Order.total`",
        "this change adds the baseline entry shop/web/admin.py::gone MUT201 `shop.models.Order.total`",
        "this change adds the baseline entry shop/web/admin.py::reopen MUT201 `shop.models.Order.status`",
    ]);
}

fn owners(name: &str, target: &str, more: &str) -> String {
    format!(
        "[[write-owners]]\nname = \"{name}\"\ntargets = [\"shop.models.Order.{target}\"]\nallowed-writers = [\"shop.store.*\", \"shop.web.*\"{more}]\n\n"
    )
}

fn entries_of_run(entries: &[(&str, u32)]) -> String {
    let entries = entries.iter().map(|(member, sites)| {
        format!(
            "  {{ rule_code = \"MUT201\", path = \"shop/admin.py\", qualname = \"run\", target = \"shop.models.Order.{member}\", count = {sites}, heuristic = {sites}, contracts = [\"every\"] }},\n"
        )
    });
    let entries: String = entries.collect();
    format!("version = 8\nentries = [\n{entries}]\n")
}

/// One call writes two members, and the report of the added contract counts both.
#[test]
fn an_added_contract_brings_no_entry_for_what_an_old_one_finds() {
    let (old, every) = (owners("zone", "status", ""), owners("every", "*", ""));
    let admin = |status: &str| {
        format!(
            "from shop.models import Order\n\n\ndef _fill(order: Order) -> None:\n    order.total = 1\n{status}\n\ndef run(order: Order) -> None:\n    _fill(order)\n"
        )
    };
    let r = Repo::new(
        "member_of_both",
        &[
            ("heki.toml", &format!("{RECORDED}{old}")),
            ("b.toml", &entries_of_run(&[])),
            ("shop/admin.py", &admin("")),
        ],
    );
    for walls in [format!("{old}{every}"), format!("{every}{old}")] {
        r.edit(&[
            ("heki.toml", &format!("{RECORDED}{walls}")),
            ("b.toml", &entries_of_run(&[("status", 1), ("total", 1)])),
            ("shop/admin.py", &admin("    order.status = \"open\"\n")),
        ]);
        r.refuses(&[
            "this change adds the baseline entry shop/admin.py::run MUT201 `shop.models.Order.status`",
        ]);
        // What it alone finds goes with it.
        r.edit(&[
            ("heki.toml", &format!("{RECORDED}{walls}")),
            ("b.toml", &entries_of_run(&[("total", 1)])),
        ]);
        r.passes();
    }
}

/// Each of two contracts allows another helper: an entry one of them has holds no site of the
/// other, also where one call reaches both helpers.
#[test]
fn an_added_contract_covers_no_site_of_the_old_ones() {
    let [first, second] = [("first", "_open"), ("second", "_shut")].map(|(name, helper)| {
        let allowed = format!(", \"shop.admin.{helper}\"");
        owners(name, "status", &allowed)
    });
    let every = owners("every", "*", "");
    let through = "\n\ndef run(order: Order) -> None:\n    _both(order)\n";
    for (caller, run) in [("run", ""), ("_both", through)] {
        let admin = |more: &str| {
            format!(
                "from shop.models import Order\n\n\ndef _open(order: Order) -> None:\n    order.status = \"open\"\n\n\ndef _shut(order: Order) -> None:\n    order.status = \"shut\"\n\n\ndef {caller}(order: Order) -> None:\n    _open(order)\n{more}{run}"
            )
        };
        let r = Repo::new(
            &format!("sites_of_two_{caller}"),
            &[
                ("heki.toml", &format!("{RECORDED}{first}{second}")),
                ("b.toml", &entries_of_run(&[("status", 1)])),
                ("shop/admin.py", &admin("")),
            ],
        );
        r.edit(&[
            ("heki.toml", &format!("{RECORDED}{first}{second}{every}")),
            ("b.toml", &entries_of_run(&[("status", 2)])),
            ("shop/admin.py", &admin("    _shut(order)\n")),
        ]);
        r.refuses(&[
            "this change lets the baseline entry shop/admin.py::run MUT201 `shop.models.Order.status` allow 2 site(s), where `HEAD` allows 1",
        ]);
    }
}

/// Which files a pattern hides is for a person to say, also for a file the run does not check.
#[test]
fn an_edited_line_of_an_ignore_file_is_refused() {
    let ignore = "# drafts\nscratch/\n*.gen.py\n!keep.gen.py\n";
    let r = Repo::new(
        "ignored",
        &[
            ("heki.toml", STATUS),
            (".hekiignore", ignore),
            ("lib/run.py", "x = 1\n"),
        ],
    );
    let edits = |file: &str, pattern: &str| {
        format!("this change edits what the ignore file `{file}` leaves out (`{pattern}`)")
    };
    r.edit(&[(
        ".hekiignore",
        &ignore.replace("scratch/", "scratch/\nshop/web/"),
    )]);
    r.refuses(&[&edits(".hekiignore", "shop/web/")]);
    r.edit(&[("shop/web/.hekiignore", "views.py\n")]);
    r.refuses_with(&["shop"], &[&edits("shop/web/.hekiignore", "views.py")]);
    r.edit(&[("shop/.gitignore", "web/\n")]);
    r.refuses_with(&["lib"], &[&edits("shop/.gitignore", "web/")]);
    // A rename is no cover for it.
    r.git(&["mv", "lib/run.py", "lib/main.py"]);
    r.edit(&[(".hekiignore", &format!("{ignore}lib/main.py\n"))]);
    r.refuses(&[&edits(".hekiignore", "lib/main.py")]);
    // The last line that matches a file decides, and a `!` keeps it.
    r.edit(&[(".hekiignore", "scratch/\n*.gen.py\n")]);
    r.refuses(&[&edits(".hekiignore", "!keep.gen.py")]);
    r.edit(&[(".hekiignore", "scratch/\n!keep.gen.py\n*.gen.py\n")]);
    r.refuses(&[&edits(".hekiignore", "*.gen.py")]);
    r.edit(&[(".hekiignore", "*.gen.py\n!keep.gen.py\nscratch/\n")]);
    r.refuses(&[&edits(".hekiignore", "scratch/")]);
    // Fewer patterns, and what is none.
    r.edit(&[(".hekiignore", "\n# generated\n*.gen.py  \r\n!keep.gen.py")]);
    r.passes();
    std::fs::remove_file(r.0.dir.join(".hekiignore")).unwrap();
    r.refuses(&[&edits(".hekiignore", "!keep.gen.py")]);
}

/// By its own patterns Git would not list it.
#[test]
fn an_ignore_file_that_ignores_itself_is_refused() {
    let r = Repo::new("hidden", &[("heki.toml", STATUS)]);
    // As a tool writes it for its cache.
    r.edit(&[
        (".ruff_cache/.gitignore", "*\n"),
        ("README.md", "A shop.\n"),
    ]);
    r.passes();
    r.edit(&[("shop/web/.gitignore", "*\n")]);
    r.refuses(&["this change edits what the ignore file `shop/web/.gitignore` leaves out (`*`)"]);
}

/// The file that a link of the repository leads to is the one heki reads.
#[cfg(unix)]
#[test]
fn a_settings_file_read_through_a_link_is_compared() {
    use std::os::unix::fs::symlink;
    let r = Repo::new(
        "links",
        &[
            ("heki.toml", "include = [\"walls/shop.toml\"]\n"),
            ("one/shop.toml", STATUS),
            ("two/shop.toml", TOTAL),
            ("patterns", "scratch/\n"),
        ],
    );
    let link = |to: &str, name: &str| {
        let link = r.0.dir.join(name);
        _ = std::fs::remove_file(&link);
        symlink(to, link).unwrap();
    };
    link("one", "walls");
    link("patterns", ".hekiignore");
    r.commit("links");
    link("two", "walls");
    r.refuses(&[
        "this change removes the write-owners contract `order-status`, which `HEAD` checks",
    ]);
    r.edit(&[("patterns", "scratch/\nshop/web/\n")]);
    r.refuses(&["this change edits what the ignore file `.hekiignore` leaves out (`shop/web/`)"]);
}

/// The run reads a pipe, and the comparison takes the entries it read.
#[cfg(unix)]
#[test]
fn a_baseline_from_a_pipe_is_read_once() {
    let r = Repo::new("pipe", &[("heki.toml", &format!("{RECORDED}{STORE_ONLY}"))]);
    r.records(&[]);
    r.commit("recorded");
    let recorded = r.0.read("b.toml");
    let path = r.0.dir.join("b.toml");
    std::fs::remove_file(&path).unwrap();
    let pipe = fifo(&path);
    let args = ["check", "--since", "HEAD", "--deny-wall-changes"];
    let (code, stdout, stderr) = from_fifo(&r.0.dir, &args, &pipe, &recorded);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

#[test]
fn an_edited_summary_snapshot_is_refused_where_the_run_compares_it() {
    let r = Repo::new("snapshot", &[("heki.toml", STATUS)]);
    let (code, _, stderr) = r.0.heki(&["snapshot", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    let path = ".heki-summary-snapshot.json";
    let compared = ["--select", "MUT103"];
    // One the change writes first is no edit.
    let (code, _, stderr) = r.denied(&compared);
    assert_eq!(code, 0, "{stderr}");
    r.commit("snapshot");
    let text = r.0.read(path);
    r.edit(&[(path, &format!("{text}\n"))]);
    r.refuses_with(
        &compared,
        &[&format!(
            "this change edits the summary snapshot `{path}`, which `HEAD` compares with"
        )],
    );
    r.edit(&[(path, &format!("{text}\n"))]);
    r.passes();
}

#[test]
fn a_fix_keeps_the_wall_changes_and_every_format_has_them() {
    let r = Repo::new("fixed", &[("heki.toml", &format!("{STATUS}\n{TOTAL}"))]);
    r.edit(&[("heki.toml", STATUS), ("shop/new.py", GROWS)]);
    let (code, stdout, stderr) = r.denied(&["--fix"]);
    assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains("Fixed 1 issue(s)"), "{stderr}");
    let removed = "error: this change removes the write-owners contract `order-total`";
    assert_eq!(stderr.matches(removed).count(), 1, "{stderr}");
    r.restore();
    for format in ["json", "github", "sarif"] {
        r.edit(&[("heki.toml", STATUS)]);
        let args = [
            "check",
            "--since",
            "HEAD",
            "--deny-wall-changes",
            "--output-format",
            format,
        ];
        let (code, stdout, stderr) = r.0.heki(&args);
        assert_eq!(code, 1, "{stdout}{stderr}");
        let removes = "removes the write-owners contract `order-total`";
        assert!(stdout.contains(removes), "{format}: {stdout}{stderr}");
        if format == "json" {
            let records: serde_json::Value = serde_json::from_str(&stdout).unwrap();
            assert_eq!(records[0]["rule_code"], "deny-wall-changes", "{stdout}");
        }
    }
}

/// A contract that `ignore` turns off is still a wall of the ref: the edit that turns it off, and one
/// of the contract, are told beside what the run does not check. No entry counts as one of an added
/// contract that the run does not check.
#[test]
fn a_contract_that_is_off_is_compared_too() {
    let off = "[lint]\nignore = [\"MUT201\", \"MUT205\"]\n\n";
    let not_checked = "so the write-owners contract `order-status` is not checked";
    let ignores = "this change edits the setting `lint.ignore` of `HEAD`";
    let edits = "this change edits the write-owners contract `order-status` (`allowed-writers`), which `HEAD` checks";
    let r = Repo::new("off", &[("heki.toml", STATUS)]);
    let refused = |config: &str, edits: &[&str]| {
        r.edit(&[("heki.toml", config)]);
        let (_, _, stderr) = r.denied(&[]);
        assert!(stderr.contains(not_checked), "{stderr}");
        r.refuses(edits);
    };
    refused(&format!("{off}{STATUS}"), &[ignores]);
    refused(&format!("{off}{STORE_ONLY}"), &[edits, ignores]);
    r.edit(&[("heki.toml", &format!("{off}{STATUS}"))])
        .commit("off");
    refused(&format!("{off}{STORE_ONLY}"), &[edits]);
    r.edit(&[("notes.txt", "")]);
    r.passes();

    let (on, recorded) = (
        format!("{RECORDED}{NO_WEB}"),
        format!("{RECORDED}{NO_WEB}\n{STORE_ONLY}"),
    );
    let r = Repo::new("off_entries", &[("heki.toml", &on)]);
    r.records(&[]);
    r.commit("recorded");
    let adds = |r: &Repo| {
        r.edit(&[("heki.toml", &recorded)]);
        r.records(&["--record-contract", "order-status"]);
    };
    adds(&r);
    r.passes();
    adds(&r);
    let entry = "this change adds the baseline entry shop/web/views.py::cancel MUT201 `shop.models.Order.status`";
    r.refuses_with(&["--ignore", "MUT201,MUT205"], &[entry]);
}

#[test]
fn the_option_goes_with_since_alone() {
    let r = Repo::new("options", &[("heki.toml", STATUS)]);
    let deny = "--deny-wall-changes";
    for args in [
        &["check", deny][..],
        &["check", "--since", "HEAD", deny, "--locked-config"],
        &["check", "--since", "HEAD", deny, "--diff"],
    ] {
        let (code, _, stderr) = r.0.heki(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
    }
}

/// Three views that change the status, which another class has too: heki ties a write to `Order` by
/// the annotation alone.
const BULK: &str = "\
from shop.models import Order


def ship(order: Order) -> None:
    order.status = \"shipped\"


def hold(order: Order) -> None:
    order.status = \"held\"


def drop(order: Order) -> None:
    order.status = \"dropped\"
";

const JOBS: &str = "class Job:\n    status: str = \"new\"\n    value: int = 0\n";

/// What a run says of a contract that checked `had` places and checks `has` now, with `left` ones
/// it cannot tie and none before.
fn takes_code_out(contract: &str, [had, has, left]: [u32; 3], fix: &str) -> String {
    format!(
        "this change takes code out of the {contract}: it checked {had} place(s) at `HEAD` and checks {has} now, and heki cannot tie {left} to it, 0 at `HEAD`; {fix}, or merge without `--deny-wall-changes` after a look"
    )
}

#[test]
fn code_that_leaves_a_contract_with_its_annotations_is_refused() {
    let files = [
        ("heki.toml", STATUS),
        ("shop/jobs.py", JOBS),
        ("shop/web/bulk.py", BULK),
    ];
    let r = Repo::new("annotations", &files);
    let untyped = BULK.replace("order: Order", "order");
    let refused = takes_code_out(
        "write-owners contract `order-status`",
        [5, 2, 3],
        "annotate the objects",
    );
    r.edit(&[("shop/web/bulk.py", &untyped)]);
    r.refuses(&[&refused]);
    // The edits of settings are told beside it.
    r.edit(&[
        ("shop/web/bulk.py", &untyped),
        ("heki.toml", &format!("exclude = [\"generated\"]\n{STATUS}")),
    ]);
    r.refuses(&[
        "this change edits the setting `exclude` of `HEAD`",
        &refused,
    ]);
    // A run over a part of the project counts nothing.
    r.edit(&[("shop/web/bulk.py", &untyped)]);
    r.passes_with(&["shop/web"]);
}

#[test]
fn code_that_goes_moves_or_comes_without_a_type_passes() {
    let files = [
        ("heki.toml", STATUS),
        ("shop/jobs.py", JOBS),
        ("shop/web/bulk.py", BULK),
    ];
    let r = Repo::new("other_code", &files);
    let (head, last) = BULK.split_at(BULK.find("def drop").unwrap());
    let untyped = last.replace("order: Order", "order");
    let import = "from shop.models import Order\n\n\n";
    // A writer goes.
    r.edit(&[("shop/web/bulk.py", head)]);
    r.passes();
    // One heki cannot tie comes.
    let comes = format!("{BULK}\n\n{}", untyped.replace("drop", "lose"));
    r.edit(&[("shop/web/bulk.py", &comes)]);
    r.passes();
    // One moves to another module.
    r.edit(&[
        ("shop/web/bulk.py", head),
        ("shop/web/single.py", &format!("{import}{last}")),
    ]);
    r.passes();
}

#[test]
fn a_package_of_a_table_with_a_name_that_loses_its_types_is_refused() {
    let domains = "[[write-owners]]\nname = \"domain-state\"\ntargets = [\"org.{domain}.model.State.*\"]\nallowed-writers = [\"org.{domain}.store.*\"]\n";
    let store = |name: &str| {
        format!(
            "from org.{name}.model import State\n\n\ndef run(state: State) -> None:\n    state.value = 1\n"
        )
    };
    let state = "class State:\n    value: int = 0\n";
    let r = Repo::new(
        "domain_types",
        &[
            ("heki.toml", domains),
            ("shop/jobs.py", JOBS),
            ("org/billing/model.py", state),
            ("org/billing/store.py", &store("billing")),
            ("org/orders/model.py", state),
            ("org/orders/store.py", &store("orders")),
        ],
    );
    let untyped = store("orders").replace("state: State", "state");
    r.edit(&[("org/orders/store.py", &untyped)]);
    r.refuses(&[&takes_code_out(
        "write-owners contract `domain-state`",
        [2, 1, 1],
        "annotate the objects",
    )]);
}

/// Two tables of a kind may have one name. Code that comes to one hides nothing that leaves the
/// other.
#[test]
fn tables_with_one_name_are_counted_apart() {
    let jobs = STATUS
        .replace("shop.models.Order", "shop.jobs.Job")
        .replace("shop.store.*", "shop.web.single.*");
    let r = Repo::new(
        "one_name",
        &[
            ("heki.toml", &format!("{STATUS}\n{jobs}")),
            ("shop/jobs.py", JOBS),
            ("shop/web/bulk.py", BULK),
        ],
    );
    let single = BULK
        .replace("shop.models", "shop.jobs")
        .replace("Order", "Job");
    r.edit(&[
        ("shop/web/bulk.py", &BULK.replace("order: Order", "order")),
        ("shop/web/single.py", &single),
    ]);
    r.refuses(&[&takes_code_out(
        "write-owners contract `order-status`",
        [5, 2, 3],
        "annotate the objects",
    )]);
}

#[test]
fn an_import_heki_cannot_name_any_more_is_refused() {
    let boundary = "[[import-boundaries]]\nname = \"store-no-web\"\nimporters = [\"shop.store\"]\nforbid-imports = [\"shop.web.*\"]\n";
    let store = "from shop.jobs import Job\nfrom shop.models import Order\n";
    let files = [
        ("heki.toml", boundary),
        ("shop/jobs.py", JOBS),
        ("shop/store.py", store),
    ];
    let r = Repo::new("computed_import", &files);
    r.edit(&[(
        "shop/store.py",
        "import importlib\n\n\ndef pay(order, name: str) -> None:\n    models = importlib.import_module(name)\n    models.pay(order)\n",
    )]);
    let (code, _, stderr) = r.denied(&[]);
    let refused = takes_code_out(
        "import-boundaries contract `store-no-web`",
        [2, 1, 1],
        "name the modules",
    );
    assert!(code == 1 && stderr.contains(&refused), "{stderr}");
}

/// Without the code of the ref nothing tells what left its contracts, and a project without a
/// contract has none to tell of.
#[cfg(unix)]
#[test]
fn code_of_the_ref_that_cannot_be_read_is_refused_where_contracts_check_it() {
    let r = Repo::new("unread_ref", &[("heki.toml", STATUS)]);
    let link = r.0.dir.join("shop/link.py");
    for (config, refused) in [(STATUS, true), ("", false)] {
        r.edit(&[("heki.toml", config)]);
        std::os::unix::fs::symlink("models.py", &link).unwrap();
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "--allow-empty", "-m", "a link"]);
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "TODO = 1\n").unwrap();
        let (code, _, stderr) = r.denied(&[]);
        let said = "error: heki could not count what the contracts of `HEAD` check (the symbolic link `shop/link.py` changed), so it cannot tell what code this change takes out of them";
        assert_eq!(
            (code, stderr.contains(said)),
            (i32::from(refused), refused),
            "{stderr}"
        );
        std::fs::remove_file(&link).unwrap();
    }
}
