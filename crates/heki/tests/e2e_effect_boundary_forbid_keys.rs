//! The lists of what an effect boundary forbids, end to end through the real binary:
//! `forbid-writes` with `allow-writes`, `forbid-reads` with `allow-reads` (attributes, names of
//! a project module, attributes of a module outside the project), `forbid-calls` with
//! `allow-calls`, and the `forbid` token `import-probes`, alone and with
//! `reads-environment`.

mod common;

use common::Project;

const MODELS: &str = "class Order:\n    def __init__(self, items):\n        self.items = items\n        self.total = 0\n        self.status = \"new\"\n";

const PRICING: &str = "from shop.core.models import Order\n\n\ndef price(order: Order) -> None:\n    order.total = sum(i.price for i in order.items)\n    order.status = \"priced\"\n";

const REPORT: &str = "from shop.core.models import Order\n\n\ndef summary(order: Order) -> str:\n    return f\"{order.status}: {order.total}\"\n";

const TAX: &str = "from shop.settings import load_rate\n\n\ndef tax(amount: float) -> float:\n    return amount * load_rate()\n";

const SETTINGS: &str = "import os\n\nDEBUG = os.environ.get(\"DEBUG\") == \"1\"\n\n\ndef load_rate() -> float:\n    return float(os.environ[\"RATE\"])\n";

const FLAGS: &str = "from shop.settings import DEBUG\n\n\ndef verbose():\n    return DEBUG\n";

const ENV: &str = "import os\nimport sys\n\n\ndef home():\n    return os.getenv(\"HOME\")\n\n\ndef via():\n    return home()\n\n\ndef platform_name():\n    return sys.platform\n\n\ndef size():\n    return sys.maxsize\n";

const PATHS: &str = "import os.path\n\n\ndef sep():\n    return os.path.sep\n";

const PROBE: &str = "import os\n\n\ndef loader():\n    try:\n        import yaml\n    except ImportError:\n        return None\n    return yaml\n\n\ndef debug():\n    return os.environ.get(\"DEBUG\")\n\n\ndef settings():\n    try:\n        import tomli\n    except ImportError:\n        tomli = None\n    return os.environ.get(\"CONFIG\"), tomli\n";

/// The toy shop of the worked examples, with `config` after its `[project]` table.
fn shop(name: &str, config: &str) -> Project {
    let p = Project::new(name);
    p.write("shop/__init__.py", "")
        .write("shop/core/__init__.py", "")
        .write("shop/core/models.py", MODELS)
        .write("shop/core/pricing.py", PRICING)
        .write("shop/core/report.py", REPORT)
        .write("shop/core/tax.py", TAX)
        .write("shop/core/flags.py", FLAGS)
        .write("shop/settings.py", SETTINGS)
        .write("shop/env.py", ENV)
        .write("shop/paths.py", PATHS)
        .write("shop/probe.py", PROBE)
        .write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"shop\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n{config}"
            ),
        );
    p
}

/// The `EFF201` reports and the warnings of `heki check` on the shop with `config`, in the
/// concise format.
fn reports(name: &str, config: &str) -> Vec<String> {
    let p = shop(name, config);
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert!(code <= 1, "{stdout}{stderr}");
    let text = format!("{stdout}{stderr}");
    let mut lines: Vec<String> = (text.lines())
        .filter(|l| l.contains(": EFF201 [") || l.starts_with("warning: "))
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

/// The `target` of each report of `heki check --output-format json` on the shop with `config`.
fn targets(name: &str, config: &str) -> Vec<String> {
    let p = shop(name, config);
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let found: serde_json::Value = serde_json::from_str(&stdout).expect(&stderr);
    let mut targets: Vec<String> = (found.as_array().unwrap().iter())
        .map(|d| d["target"].as_str().unwrap().to_owned())
        .collect();
    targets.sort();
    targets
}

fn boundary(name: &str, keys: &str) -> String {
    format!("[[tool.heki.effect-boundaries]]\nname = \"{name}\"\n{keys}")
}

/// `forbid-writes` lists what the scopes must not write, and `allow-writes` the exceptions: a
/// glob entry reports each attribute written, under its name.
#[test]
fn forbid_writes_reports_the_writes_allow_writes_does_not_name() {
    let only_total = boundary(
        "pricing-sets-only-the-total",
        "scopes = [\"shop.core.pricing\"]\nforbid-writes = [\"Order.*\"]\nallow-writes = [\"Order.total\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_writes_allowed", &only_total),
        [
            "shop/core/pricing.py:6:5: EFF201 [error, heuristic] `price` writes `Order.status` (by attribute), which effect boundary `pricing-sets-only-the-total` forbids"
        ]
    );
    let every = boundary(
        "b",
        "scopes = [\"shop.core.pricing\"]\nforbid-writes = [\"Order.*\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_writes_all", &every),
        [
            "shop/core/pricing.py:5:5: EFF201 [error, heuristic] `price` writes `Order.total` (by attribute), which effect boundary `b` forbids",
            "shop/core/pricing.py:6:5: EFF201 [error, heuristic] `price` writes `Order.status` (by attribute), which effect boundary `b` forbids",
        ]
    );
    assert_eq!(
        targets("forbid_keys_writes_targets", &every),
        ["b:Order.status", "b:Order.total"]
    );
}

/// `forbid-reads` reports the reads of what it lists and nothing else, also of a name of a
/// project module, by its entry or, for a glob, by the name read.
#[test]
fn forbid_reads_reports_the_reads_of_its_entries() {
    let status = boundary(
        "report-reads-no-status",
        "scopes = [\"shop.core.report\"]\nforbid-reads = [\"Order.status\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_reads", &status),
        [
            "shop/core/report.py:5:15: EFF201 [error, heuristic] `summary` reads `Order.status` (by attribute), which effect boundary `report-reads-no-status` forbids"
        ]
    );
    for entry in ["shop.settings.DEBUG", "shop.settings.*"] {
        let module_name = boundary(
            "b",
            &format!("scopes = [\"shop.core.flags\"]\nforbid-reads = [\"{entry}\"]\n"),
        );
        assert_eq!(
            reports("forbid_keys_module_name", &module_name),
            [
                "shop/core/flags.py:1:27: EFF201 [error, heuristic] `<module>` reads `shop.settings.DEBUG` (through an import), which effect boundary `b` forbids",
                "shop/core/flags.py:5:12: EFF201 [error, heuristic] `verbose` reads `shop.settings.DEBUG` (through an import), which effect boundary `b` forbids",
            ],
            "{entry}"
        );
    }
}

/// An entry of `forbid-reads` names an attribute of a module outside the project by its full
/// name, and an `allow-reads` entry naming one allows its reads.
#[test]
fn forbid_reads_and_allow_reads_name_attributes_outside_the_project() {
    let both = boundary(
        "b",
        "scopes = [\"shop.env\"]\nforbid-reads = [\"sys.platform\", \"sys.maxsize\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_outside_reads", &both),
        [
            "shop/env.py:14:12: EFF201 [error, heuristic] `platform_name` reads `sys.platform` (as a module attribute), which effect boundary `b` forbids",
            "shop/env.py:18:12: EFF201 [error, heuristic] `size` reads `sys.maxsize` (as a module attribute), which effect boundary `b` forbids",
        ]
    );
    let allowed = boundary(
        "b",
        "scopes = [\"shop.env\"]\nforbid-reads = [\"sys.platform\", \"sys.maxsize\"]\nallow-reads = [\"sys.platform\", \"sys.argv\"]\nunused-allowances = \"warning\"\n",
    );
    assert_eq!(
        reports("forbid_keys_outside_allowed", &allowed),
        [
            "shop/env.py:18:12: EFF201 [error, heuristic] `size` reads `sys.maxsize` (as a module attribute), which effect boundary `b` forbids",
            "warning: `allow-reads` entry `sys.argv` of effect-boundaries `b` (from pyproject.toml:11; contract at pyproject.toml:7) allowed no access in the analyzed files",
        ]
    );
    // A glob entry reports each attribute read under its name, and not the module read to
    // reach it, also where a glob names the module.
    let glob = boundary(
        "b",
        "scopes = [\"shop.env\"]\nforbid-reads = [\"sys.*\"]\nallow-reads = [\"sys.platform\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_outside_glob", &glob),
        [
            "shop/env.py:18:12: EFF201 [error, heuristic] `size` reads `sys.maxsize` (as a module attribute), which effect boundary `b` forbids"
        ]
    );
    assert_eq!(
        targets("forbid_keys_outside_glob_targets", &glob),
        ["b:reads:sys.maxsize"]
    );
    for entry in ["os.path.*", "os.pat?.*"] {
        let module = boundary(
            "b",
            &format!("scopes = [\"shop.paths\"]\nforbid-reads = [\"{entry}\"]\n"),
        );
        assert_eq!(
            reports("forbid_keys_outside_module_glob", &module),
            [
                "shop/paths.py:5:12: EFF201 [error, heuristic] `sep` reads `os.path.sep` (as a module attribute), which effect boundary `b` forbids"
            ],
            "{entry}"
        );
    }
}

/// `forbid-calls` lists the callees the scopes must not reach, outside the project too, and
/// `allow-calls` the ones whose calls are not followed.
#[test]
fn forbid_calls_reports_the_calls_allow_calls_does_not_stop() {
    let none = boundary(
        "pricing-calls-no-report",
        "scopes = [\"shop.core.pricing\"]\nforbid-calls = [\"shop.core.report.summary\"]\n",
    );
    assert!(reports("forbid_keys_calls_none", &none).is_empty());
    let rate = boundary(
        "b",
        "scopes = [\"shop.core.tax\"]\nforbid-calls = [\"shop.settings.load_rate\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_calls", &rate),
        [
            "shop/core/tax.py:5:21: EFF201 [error, heuristic] `tax` calls `shop.settings.load_rate`, which effect boundary `b` forbids"
        ]
    );
    let getenv = "scopes = [\"shop.env.via\"]\nforbid-calls = [\"os.getenv\"]\n";
    assert_eq!(
        reports("forbid_keys_calls_outside", &boundary("b", getenv)),
        [
            "shop/env.py:10:12: EFF201 [error, heuristic] `via` calls `os.getenv` (via `shop.env.home`), which effect boundary `b` forbids"
        ]
    );
    let allowed = format!("{getenv}allow-calls = [\"shop.env.home\"]\n");
    assert!(reports("forbid_keys_calls_allowed", &boundary("b", &allowed)).is_empty());
}

/// The `forbid` token `import-probes` forbids the import probes alone, under its own name, also
/// beside `reads-environment`: a function probing an import and reading a variable has one report
/// under each token, so adding either token leaves the reports of the other as they were.
#[test]
fn import_probes_is_a_token_of_its_own() {
    let probes = boundary(
        "portable-build",
        "scopes = [\"shop.probe\"]\nforbid = [\"import-probes\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_probes", &probes),
        [
            "shop/probe.py:18:16: EFF201 [error, heuristic] `settings` reads the environment (probes the import of `tomli`), which effect boundary `portable-build` forbids",
            "shop/probe.py:6:16: EFF201 [error, heuristic] `loader` reads the environment (probes the import of `yaml`), which effect boundary `portable-build` forbids",
        ]
    );
    assert_eq!(
        targets("forbid_keys_probes_target", &probes),
        [
            "portable-build:import-probes",
            "portable-build:import-probes"
        ]
    );
    let reads = boundary(
        "portable-build",
        "scopes = [\"shop.probe\"]\nforbid = [\"reads-environment\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_probes_reads", &reads),
        [
            "shop/probe.py:13:12: EFF201 [error, heuristic] `debug` reads the environment (reads `os.environ`), which effect boundary `portable-build` forbids",
            "shop/probe.py:21:12: EFF201 [error, heuristic] `settings` reads the environment (reads `os.environ`), which effect boundary `portable-build` forbids",
        ]
    );
    let both = boundary(
        "portable-build",
        "scopes = [\"shop.probe\"]\nforbid = [\"reads-environment\", \"import-probes\"]\n",
    );
    assert_eq!(
        reports("forbid_keys_probes_environment", &both),
        [
            "shop/probe.py:13:12: EFF201 [error, heuristic] `debug` reads the environment (reads `os.environ`), which effect boundary `portable-build` forbids",
            "shop/probe.py:18:16: EFF201 [error, heuristic] `settings` reads the environment (probes the import of `tomli`), which effect boundary `portable-build` forbids",
            "shop/probe.py:21:12: EFF201 [error, heuristic] `settings` reads the environment (reads `os.environ`), which effect boundary `portable-build` forbids",
            "shop/probe.py:6:16: EFF201 [error, heuristic] `loader` reads the environment (probes the import of `yaml`), which effect boundary `portable-build` forbids",
        ]
    );
    assert_eq!(
        targets("forbid_keys_probes_environment_targets", &both),
        [
            "portable-build:import-probes",
            "portable-build:import-probes",
            "portable-build:reads-environment",
            "portable-build:reads-environment",
        ]
    );
}

/// The new keys are judged like the others: an entry naming nothing is warned, an allowance that
/// allowed nothing too, and a defaults table gives `forbid-writes` to its tables.
#[test]
fn forbid_keys_are_judged_and_defaulted() {
    let judged = boundary(
        "b",
        "scopes = [\"shop.core.pricing\", \"shop.env\"]\nforbid-writes = [\"Order.*\"]\nallow-writes = [\"Order.total\", \"Order.items\"]\nforbid-reads = [\"Order.nope\"]\nforbid-calls = [\"shop.core.report.nothing\"]\nunused-allowances = \"warning\"\n",
    );
    assert_eq!(
        reports("forbid_keys_judged", &judged),
        [
            "shop/core/pricing.py:6:5: EFF201 [error, heuristic] `price` writes `Order.status` (by attribute), which effect boundary `b` forbids",
            "warning: `allow-writes` entry `Order.items` of effect-boundaries `b` (from pyproject.toml:11; contract at pyproject.toml:7) allowed no access in the analyzed files",
            "warning: `forbid-calls` entry `shop.core.report.nothing` of effect-boundaries `b` (from pyproject.toml:13; contract at pyproject.toml:7) names no function, method, or class in the analyzed files",
            "warning: `forbid-reads` entry `Order.nope` of effect-boundaries `b` (from pyproject.toml:12; contract at pyproject.toml:7) names no attribute, method, or `__dict__` key of `Order` in the analyzed files",
        ]
    );
    let defaulted = format!(
        "[tool.heki.effect-boundaries-defaults]\nforbid-writes = [\"Order.*\"]\n\n{}",
        boundary(
            "b",
            "scopes = [\"shop.core.pricing\"]\nallow-writes = [\"Order.total\"]\n"
        )
    );
    assert_eq!(
        reports("forbid_keys_defaults", &defaulted),
        [
            "shop/core/pricing.py:6:5: EFF201 [error, heuristic] `price` writes `Order.status` (by attribute), which effect boundary `b` forbids"
        ]
    );
}
