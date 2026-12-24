//! What `heki inspect --contracts` says each contract checked: the definitions it guards, the places
//! heki tied to it, those it could not tie, and those that break it.

mod common;

use common::Project;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The JSON of `heki inspect --contracts ARGS`.
fn inspected(p: &Project, args: &[&str]) -> Value {
    let mut all = vec!["inspect", "--contracts", "--output-format", "json"];
    all.extend(args);
    let (code, out, err) = p.heki(&all);
    assert_eq!(code, 0, "{out}{err}");
    serde_json::from_str(&out).unwrap()
}

/// `[definitions, checked, unresolved, violations]` of `counts`, a contract or the total.
fn numbers(counts: &Value) -> [Value; 4] {
    [
        "matched_definitions",
        "checked_sites",
        "unresolved_sites",
        "violations",
    ]
    .map(|key| {
        let count = counts.get(key);
        count.unwrap_or_else(|| panic!("{key}: {counts}")).clone()
    })
}

/// [`numbers`] of the only contract of the project.
fn counted(p: &Project) -> [Value; 4] {
    let report = inspected(p, &[]);
    assert_eq!(report["contracts"].as_array().unwrap().len(), 1);
    numbers(&report["contracts"][0])
}

/// The reports of `code` in a `heki check` of the project.
fn reports(p: &Project, code: &str) -> Vec<Value> {
    let args = [
        "--output-format",
        "json",
        "--extend-select",
        "MUT205,MUT206,MUT207,IMP202",
    ];
    let (exit, out, err) = p.check(&args);
    assert!(exit == 0 || exit == 1, "{exit}: {out}{err}");
    let mut found: Vec<Value> = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    found.retain(|d| d["rule_code"] == code);
    found
}

/// The places the reports of `code` stand for in a `heki check` of the project.
fn reported(p: &Project, code: &str) -> u64 {
    (reports(p, code).iter())
        .map(|d| d.get("sites").map_or(1, |sites| sites.as_u64().unwrap()))
        .sum()
}

/// Where the reports of `code` in a `heki check` of the project are, each place once.
fn reported_at(p: &Project, code: &str) -> BTreeSet<(String, u64)> {
    (reports(p, code).iter())
        .map(|d| {
            let start = d["span"]["start"].as_u64().unwrap();
            (d["path"].as_str().unwrap().to_owned(), start)
        })
        .collect()
}

/// A small generator of numbers, the same for the same seed.
struct Drawn(u64);

impl Drawn {
    fn below(&mut self, n: usize) -> usize {
        self.0 = (self.0.wrapping_mul(6_364_136_223_846_793_005))
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
}

const MODEL: &str = "\
class Order:
    def __init__(self) -> None:
        self.status = 'new'
        self._fill()

    def _fill(self) -> None:
        self.status = 'filled'
        print(self.status)
        self.close()

    def reset(self) -> None:
        self.status = 'new'
        print(self.status)

    def close(self) -> None:
        print('closed')

    def finish(self) -> None:
        self.close()


class Cart:
    def __init__(self) -> None:
        self.status = 'open'

    def close(self) -> None:
        print('closed')
";

/// Functions that write, read, and call what the contracts guard, each on an object heki knows or
/// does not know. A private helper has one caller, so that each place is reported once.
const FUNCTIONS: [&str; 12] = [
    "def f@(o: Order) -> None:\n    o.status = 'x'\n",
    "def f@(o):\n    o.status = 'x'\n",
    "def f@(o: Order) -> None:\n    print(o.status)\n    o.close()\n",
    "def f@(o):\n    print(o.status)\n    o.close()\n",
    "def f@() -> Order:\n    o = Order()\n    o.status = 'x'\n    return o\n",
    "def _h@(o: Order) -> None:\n    o.status = 'x'\n    o.status = 'y'\n    print(o.status)\n    o.close()\n\n\ndef f@(o: Order) -> None:\n    _h@(o)\n",
    "def _h@(o):\n    o.status = 'x'\n    print(o.status)\n    o.close()\n\n\ndef f@(o: Order) -> None:\n    _h@(o)\n",
    "def f@(orders: list[Order]) -> None:\n    for o in orders:\n        o.status = 'x'\n        o.close()\n",
    "def f@(o: Cart) -> None:\n    o.status = 'x'\n    print(o.status)\n    o.close()\n",
    "def f@(orders) -> None:\n    for o in orders:\n        o.status += 'x'\n",
    "def f@(o: Order) -> None:\n    def inner() -> None:\n        o.status = 'x'\n        o.close()\n\n    inner()\n",
    "def _h@(o):\n    o.status = 'x'\n    o.close()\n\n\ndef f@(o) -> None:\n    _h@(o)\n",
];

/// A project of functions drawn from [`FUNCTIONS`] in four modules.
fn drawn(name: &str, seed: u64) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "").write("app/model.py", MODEL);
    let mut next = Drawn(seed);
    for m in 0..4 {
        let mut text = "from app.model import Cart, Order\n".to_owned();
        for f in 0..5 {
            let function = FUNCTIONS[next.below(FUNCTIONS.len())];
            text += &format!("\n\n{}", function.replace('@', &f.to_string()));
        }
        p.write(&format!("app/m{m}.py"), &text);
    }
    p
}

/// `checked_sites` of an owner contract are the places it reports when it allows nobody, and
/// `unresolved_sites` those it reports with `unresolved = "report"`: over drawn projects, for each
/// kind and each setting that decides which place is judged where.
#[test]
fn the_places_counted_are_those_a_contract_reports() {
    let kinds = [
        (
            "write-owners",
            "app.model.Order.status",
            "writers",
            ["MUT201", "MUT205"],
        ),
        (
            "read-owners",
            "app.model.Order.status",
            "readers",
            ["MUT203", "MUT206"],
        ),
        (
            "call-owners",
            "app.model.Order.close",
            "callers",
            ["MUT204", "MUT207"],
        ),
    ];
    let mut all = [0, 0, 0];
    for seed in 0..6 {
        let p = drawn("coverage_oracle", seed);
        for (kind, target, who, [tied, untied]) in kinds {
            for unresolved in ["unique", "ignore", "report"] {
                let config = |keys: &str, unresolved: &str| {
                    p.write(
                        "heki.toml",
                        &format!(
                            "[[{kind}]]\nname = \"guard\"\ntargets = [\"{target}\"]\nunresolved = \"{unresolved}\"\n{keys}\n"
                        ),
                    );
                };
                let judged = ["", "attribution = \"lexical\"\n"][next_of(seed, unresolved)];
                let allowed = format!(
                    "{judged}allowed-{who} = [\"app.m0.*\", \"app.m1.f1\"]\nown-receiver = \"allow\""
                );
                config(judged, unresolved);
                let checked = reported(&p, tied);
                config(&allowed, "report");
                let unseen = reported(&p, untied);
                config(&allowed, unresolved);
                let broken = reported(&p, tied);
                let what = format!("seed {seed} {kind} {unresolved} {judged}");
                assert_eq!(
                    counted(&p),
                    [json!(1), json!(checked), json!(unseen), json!(broken)],
                    "{what}"
                );
                // A contract that forbids some functions judges the others too.
                config(
                    &format!("{judged}forbidden-{who} = [\"app.m2.*\"]"),
                    unresolved,
                );
                assert_eq!(counted(&p)[1], json!(checked), "{what}");
                for (sum, count) in all.iter_mut().zip([checked, unseen, broken]) {
                    *sum += count;
                }
            }
        }
    }
    assert!(all.iter().all(|&sum| sum > 100), "{all:?}");
}

/// Which attribution a drawn project is judged by.
fn next_of(seed: u64, unresolved: &str) -> usize {
    (seed as usize + unresolved.len()) % 2
}

/// The import statements a contract judges are those it reports when it allows none, less those
/// whose module heki cannot name. One that follows the imports judges the same statements of its
/// importers, and by what they lead to too: a statement may be both judged and unresolved.
#[test]
fn the_imports_counted_are_those_a_contract_judges() {
    let imports = [
        "import json",
        "import app.m0",
        "from app.m1 import f",
        "from app import m2",
        "import importlib\n\n\ndef load(name: str) -> None:\n    importlib.import_module(name)\n    importlib.import_module('app.' + name)\n    importlib.import_module('json.' + name)",
        "def late() -> None:\n    import app.m3",
        "import typing\n\nif typing.TYPE_CHECKING:\n    import app.m0",
        "import app.free",
    ];
    let mut all = [0, 0, 0];
    for seed in 0..8 {
        let p = Project::new("coverage_imports");
        p.write("app/__init__.py", "")
            .write("app/free.py", "import app.m2\n");
        let mut next = Drawn(seed);
        for m in 0..5 {
            let text: Vec<&str> = (0..3).map(|_| imports[next.below(imports.len())]).collect();
            p.write(
                &format!("app/m{m}.py"),
                &(text.join("\n") + "\n\n\nf = 1\n"),
            );
        }
        let config = |keys: &str| {
            p.write(
                "heki.toml",
                &format!("[[import-boundaries]]\nname = \"guard\"\n{keys}\n"),
            );
        };
        let importers = "importers = [\"app.m*\"]\nexclude = [\"app.m4\"]";
        config(&format!("{importers}\nunresolved = \"report\""));
        let every = &reported_at(&p, "IMP201") | &reported_at(&p, "IMP202");
        for keys in [
            "forbid-imports = [\"app.m2.*\", \"app.m0.*\"]\nallow-imports = [\"app.m2\"]",
            "allow-imports = [\"<stdlib>\", \"app.m1\", \"app.m0\"]",
        ] {
            let keys = format!("{importers}\n{keys}");
            config(&format!("{keys}\nunresolved = \"report\""));
            let named = &every - &reported_at(&p, "IMP202");
            for reach in ["statement", "all"] {
                let keys = format!("{keys}\nreach = \"{reach}\"");
                config(&format!("{keys}\nunresolved = \"report\""));
                let open = reported_at(&p, "IMP202");
                config(&keys);
                let broken = reported_at(&p, "IMP201");
                let judged = &named | &broken;
                let sizes = [4, judged.len(), open.len(), broken.len()];
                assert_eq!(counted(&p), sizes.map(|n| json!(n)), "seed {seed} {keys}");
                let both = judged.intersection(&open).count();
                assert!(both == 0 || reach == "all", "seed {seed} {keys}");
                for (sum, count) in all.iter_mut().zip([open.len(), broken.len(), both]) {
                    *sum += count;
                }
            }
        }
    }
    assert!(all.iter().all(|&sum| sum > 20), "{all:?}");
}

/// The project of `files` with one contract, a table of `kind` holding `keys`.
fn guarded(name: &str, (kind, keys): (&str, &str), files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", &format!("[[{kind}]]\nname = \"c\"\n{keys}\n"));
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

/// The first import of a chain a contract reports is an import it checked.
#[test]
fn an_import_is_judged_by_what_it_leads_to() {
    let keys = |more: &str| format!("importers = [\"a\"]\nreach = \"all\"\n{more}");
    let open = "import importlib\n\nimportlib.import_module(input())\n";
    // Which name of `pkg` the import takes is open, and `pkg` loads a module not allowed.
    let files = [
        ("a.py", "from pkg import foo\n"),
        ("pkg/__init__.py", "import json\n"),
    ];
    let p = guarded(
        "coverage_both",
        ("import-boundaries", &keys("allow-imports = [\"pkg\"]")),
        &files,
    );
    assert_eq!(counted(&p), [json!(1), json!(1), json!(1), json!(1)]);
    assert!(!text_of(&p).contains("checked nothing"));
    // The module `a` imports is known, and what that one loads is not.
    let p = guarded(
        "coverage_open_behind",
        ("import-boundaries", &keys("forbid-imports = [\"json\"]")),
        &[("a.py", "import b\n"), ("b.py", open)],
    );
    assert_eq!(counted(&p), [json!(1), json!(1), json!(1), json!(0)]);
}

/// The importers the walks of a contract leave when they reach their budget are not judged: their
/// imports count nothing, and the view says how many they are in the words of the check.
#[test]
fn importers_left_unjudged_are_told_apart() {
    let p = guarded(
        "coverage_left",
        (
            "import-boundaries",
            "importers = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"",
        ),
        &[("c/__init__.py", ""), ("c/m499.py", "import json\n")],
    );
    for i in 0..499 {
        p.write(&format!("c/m{i}.py"), &format!("import c.m{}\n", i + 1));
    }
    // Each module of the chain imports one module, and each judged breaks the contract.
    let broken = reported_at(&p, "IMP201").len();
    assert_eq!(
        counted(&p),
        [json!(501), json!(broken), json!(0), json!(broken)]
    );
    let left = 500 - broken;
    assert!(left > 0);
    let judged = broken + 1;
    let warning = format!(
        "the `import-boundaries` contract `c` judged {judged} of its 501 importers before its walks reached their budget: the {left} left ("
    );
    for (_, out, err) in [p.check(&[]), p.heki(&["inspect", "--contracts"])] {
        assert!(err.contains(&warning), "{out}{err}");
    }
}

/// The run that counts what heki cannot resolve takes more steps than the check: what it left is
/// told where its count is shown, though the check judged every importer.
#[test]
fn importers_left_by_a_count_alone_are_told() {
    let keys = "importers = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"";
    let files = [
        ("c/__init__.py", ""),
        ("c/m499.py", "__import__(input())\n"),
    ];
    let p = guarded("coverage_left_open", ("import-boundaries", keys), &files);
    for i in 0..499 {
        p.write(&format!("c/m{i}.py"), &format!("import c.m{}\n", i + 1));
    }
    let [importers, checked, unresolved, _] = counted(&p);
    assert_eq!([importers, checked], [json!(501), json!(499)]);
    assert!(unresolved.as_u64().unwrap() < 499, "{unresolved}");
    let left = |args: &[&str]| {
        let (code, _, err) = p.heki(args);
        assert_eq!(code, 0, "{err}");
        let told = |line: &&str| line.contains("before its walks reached their budget");
        err.lines().filter(told).map(str::to_owned).collect()
    };
    let told: Vec<String> = left(&["inspect", "--contracts"]);
    let [line] = &told[..] else {
        panic!("{told:?}");
    };
    let start = "warning: incomplete counts: in a run that counts places, the `import-boundaries` contract `c` judged ";
    assert!(line.starts_with(start), "{line}");
    let none: Vec<String> = Vec::new();
    assert_eq!(left(&["check"]), none);
    assert_eq!(
        left(&["inspect", "--contracts", "--ignore", "IMP202"]),
        none
    );
}

/// Contracts that differ in their importers alone share a walk, and in the run that counts what heki
/// cannot resolve so do those that differ in `unresolved`: each counts, and leaves, what it does
/// alone.
#[test]
fn contracts_that_share_a_walk_count_what_each_does_alone() {
    let p = Project::new("coverage_shared");
    p.write("c/__init__.py", "")
        .write("c/m499.py", "import json\n__import__(input())\n");
    for i in 0..499 {
        p.write(&format!("c/m{i}.py"), &format!("import c.m{}\n", i + 1));
    }
    let told = |config: &str| -> BTreeSet<String> {
        p.write("heki.toml", config);
        let report = inspected(&p, &[]);
        let contracts = report["contracts"].as_array().unwrap().iter();
        let counts = contracts.map(|c| format!("{} {:?}", c["name"], numbers(c)));
        let mut told: BTreeSet<String> = counts.collect();
        for args in [&["check"][..], &["inspect", "--contracts"]] {
            let (_, _, err) = p.heki(args);
            let left = err
                .lines()
                .filter(|line| line.contains("reached their budget"));
            told.extend(left.map(|line| format!("{}: {line}", args[0])));
        }
        told
    };
    let contracts = [
        ("all", "c.*", ""),
        ("some", "c.m4*", ""),
        ("open", "c.*", "unresolved = \"report\"\n"),
    ]
    .map(|(name, importers, more)| {
        format!(
            "[[import-boundaries]]\nname = \"{name}\"\nimporters = [\"{importers}\"]\n\
             forbid-imports = [\"json\"]\nreach = \"all\"\n{more}"
        )
    });
    let alone: BTreeSet<String> = contracts.iter().flat_map(|c| told(c)).collect();
    let left = alone.iter().filter(|line| line.contains("budget")).count();
    assert!(left >= 4, "{alone:#?}");
    assert_eq!(told(&contracts.concat()), alone);
}

/// An import of a module the project does not have is checked by a contract that forbids imports,
/// and not by one that only lists what it allows. So is an import by one of several names.
#[test]
fn an_import_of_a_missing_module_is_checked_where_the_contract_judges_it() {
    let by_name = "LOADERS = {'one': 'pkg.one', 'two': 'pkg.two'}\n\n\ndef load(key):\n    __import__(LOADERS[key])\n";
    let twice = "import pkg.missing\nimport pkg.missing\n";
    for reach in ["statement", "all"] {
        for (importer, more, checked, violations) in [
            ("import pkg.missing\n", "allow-imports = [\"pkg\"]\n", 0, 0),
            (by_name, "allow-imports = [\"pkg\"]\n", 0, 0),
            (
                "import pkg.missing\n",
                "forbid-imports = [\"json\"]\n",
                1,
                0,
            ),
            (by_name, "forbid-imports = [\"json\"]\n", 1, 0),
            (by_name, "forbid-imports = [\"pkg.*\"]\n", 1, 1),
            // A walk tells of a missing module once, and the count holds both imports.
            (
                twice,
                "forbid-imports = [\"pkg.missing\"]\n",
                2,
                if reach == "all" { 1 } else { 2 },
            ),
        ] {
            let files = [("a.py", importer), ("pkg/__init__.py", "")];
            let keys = format!("importers = [\"a\"]\n{more}reach = \"{reach}\"");
            let p = guarded("coverage_missing", ("import-boundaries", &keys), &files);
            assert_eq!(
                p.check(&[]).0,
                i32::from(violations > 0),
                "{keys}{importer}"
            );
            let counts = [1, checked, 0, violations].map(Value::from);
            assert_eq!(counted(&p), counts, "{keys}\n{importer}");
        }
    }
}

/// The modules of a boundary are those whose imports it judges.
#[test]
fn the_modules_of_a_boundary_are_those_it_judges() {
    let files = [("a.py", ""), ("b.py", ""), ("c.py", "")];
    let cases = [
        ("independent = [\"a\", \"b\"]", 2),
        ("independent = [\"a\", \"b\"]\nexclude = [\"a\"]", 1),
        ("independent = [\"a\", \"b\"]\nexclude = [\"a\", \"b\"]", 0),
        // Nothing the highest layer imports breaks the order.
        ("layers = [\"a\", \"b\", \"c\"]", 2),
        (
            "importers = [\"*\"]\nexclude = [\"c\"]\nforbid-imports = [\"a\"]",
            2,
        ),
    ];
    for (keys, modules) in cases {
        let p = guarded("coverage_modules", ("import-boundaries", keys), &files);
        assert_eq!(counted(&p)[0], json!(modules), "{keys}");
    }
}

const ORDER_CONFIG: &str = r#"[[write-owners]]
name = "order-status"
targets = ["shop.model.Order.status"]
allowed-writers = ["shop.store.*"]
"#;

/// A project whose `shop.model.Order` has a `status` one contract guards, with `files` beside it.
fn orders(name: &str, more: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", &format!("{ORDER_CONFIG}{more}"))
        .write("shop/__init__.py", "")
        .write(
            "shop/model.py",
            "class Order:\n    def __init__(self) -> None:\n        self.status = 'new'\n",
        );
    for (path, text) in files {
        p.write(path, text);
    }
    p
}

const CART: (&str, &str) = (
    "shop/cart.py",
    "class Cart:\n    def __init__(self) -> None:\n        self.status = 'open'\n",
);

/// The text of `heki inspect --contracts`.
fn text_of(p: &Project) -> String {
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    out
}

#[test]
fn a_contract_over_objects_of_unknown_type_checked_nothing() {
    let save = "def save(order):\n    order.status = 'saved'\n";
    let views = "def cancel(order):\n    order.status = 'gone'\n";
    let files = [CART, ("shop/api.py", save), ("shop/views.py", views)];
    let p = orders("coverage_untyped", "", &files);
    let (code, out, _) = p.check(&[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(counted(&p), [json!(1), json!(0), json!(2), json!(0)]);
    let out = text_of(&p);
    let expected = "
Contract                      Definitions  Checked  Unresolved  Violations  Baseline sites
write-owners  `order-status`            1        0           2           0               -
";
    assert!(out.contains(expected), "{out}");
    let expected = "
Contracts that checked nothing:
  write-owners `order-status` (heki.toml:1): 2 place(s) are on objects of unknown type
";
    assert!(out.contains(expected), "{out}");
}

#[test]
fn a_contract_that_reports_nothing_checked_the_writes_it_allows() {
    let store = "from shop.model import Order\n\n\ndef save(order: Order) -> None:\n    order.status = 'saved'\n";
    let p = orders("coverage_typed", "", &[("shop/store.py", store)]);
    assert_eq!(counted(&p), [json!(1), json!(1), json!(0), json!(0)]);
    assert!(!text_of(&p).contains("checked nothing"));
}

#[test]
fn a_contract_that_ignores_what_it_cannot_tie_counts_it() {
    let kinds = [
        (
            "write-owners",
            "shop.model.Order.status",
            "order.status = 1",
        ),
        (
            "read-owners",
            "shop.model.Order.status",
            "print(order.status)",
        ),
        ("call-owners", "shop.model.Order.ship", "order.ship()"),
    ];
    for (kind, target, code) in kinds {
        let save = format!("def save(order):\n    {code}\n");
        let p = orders("coverage_ignored", "", &[("shop/api.py", &save)]);
        let model = "class Order:\n    def __init__(self) -> None:\n        self.status = 'new'\n\n    def ship(self) -> None:\n        pass\n";
        p.write("shop/model.py", model).write(
            "heki.toml",
            &format!(
                "[[{kind}]]\nname = \"c\"\ntargets = [\"{target}\"]\nunresolved = \"ignore\"\n"
            ),
        );
        assert_eq!(p.check(&[]).0, 0);
        assert_eq!(
            counted(&p),
            [json!(1), json!(0), json!(1), json!(0)],
            "{kind}"
        );
    }
}

/// An entry that `heki check` reports as naming nothing, since the contract ignores the accesses
/// that may be of it, names nothing for the counts either.
#[test]
fn what_the_counts_read_more_names_no_entry() {
    let p = orders(
        "coverage_ignored_name",
        "\n[[read-owners]]\nname = \"gone\"\ntargets = [\"shop.model.Order.gone\"]\nunresolved = \"ignore\"\n",
        &[("shop/api.py", "def show(order):\n    print(order.gone)\n")],
    );
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("`shop.model.Order.gone`"), "{err}");
    let report = inspected(&p, &[]);
    assert_eq!(
        numbers(&report["contracts"][1]),
        [json!(0), json!(0), json!(1), json!(0)]
    );
}

#[test]
fn a_write_in_a_helper_counts_where_it_is_and_once() {
    let api = "from shop.model import Order\n\n\ndef _set(order: Order) -> None:\n    order.status = 'x'\n\n\ndef a(order: Order) -> None:\n    _set(order)\n\n\ndef b(order: Order) -> None:\n    _set(order)\n\n\ndef made() -> Order:\n    order = Order()\n    order.status = 'made'\n    return order\n";
    let p = orders("coverage_helper", "", &[("shop/api.py", api)]);
    // Two reports of one place, and neither the initialization nor the write of a new object.
    assert_eq!(reported(&p, "MUT201"), 2);
    assert_eq!(counted(&p), [json!(1), json!(1), json!(0), json!(1)]);
}

#[test]
fn violations_leave_out_what_a_comment_suppresses_and_hold_the_baseline() {
    let api = "from shop.model import Order\n\n\ndef a(order: Order) -> None:\n    order.status = 'x'  # heki: ignore[MUT201]\n\n\ndef b(order: Order) -> None:\n    order.status = 'y'\n\n\ndef c(order: Order) -> None:\n    order.status = 'z'\n";
    let p = orders("coverage_violations", "", &[("shop/api.py", api)]);
    let baseline = ["--update-baseline", "--baseline", "b.toml"];
    assert_eq!(p.check(&baseline).0, 0);
    let report = inspected(&p, &["--baseline", "b.toml"]);
    let contract = &report["contracts"][0];
    assert_eq!(numbers(contract), [json!(1), json!(3), json!(0), json!(2)]);
    assert_eq!(contract["baseline_sites"], json!(2));
    assert_eq!(numbers(&report["total"]), numbers(contract));
}

#[test]
fn a_run_that_cannot_count_gives_no_number() {
    let save = "def save(order):\n    order.status = 'saved'\n";
    let p = orders("coverage_partial", "", &[("shop/web/api.py", save)]);
    let none = Value::Null;
    let nothing = [none.clone(), none.clone(), none.clone(), none.clone()];
    let part = inspected(&p, &["shop/web"]);
    assert_eq!(numbers(&part["contracts"][0]), nothing);
    let (_, out, _) = p.heki(&["inspect", "--contracts", "shop/web"]);
    assert!(!out.contains("Checked"), "{out}");
    let no_strict = inspected(&p, &["--ignore", "MUT205"]);
    assert_eq!(
        numbers(&no_strict["contracts"][0]),
        [json!(1), json!(0), none.clone(), json!(0)]
    );
    let neither = inspected(&p, &["--ignore", "MUT201,MUT205"]);
    assert_eq!(numbers(&neither["contracts"][0]), nothing);
    // No rule says of these kinds how many definitions they name, nor of the last two what heki
    // cannot tie to them.
    let [zero, two] = [json!(0), json!(2)];
    for (kind, rule, keys, numbers_of, why) in [
        (
            "effect-boundaries",
            "EFF201",
            "scopes = [\"shop.web.*\"]\nforbid = [\"sleep\"]\nforbid-writes = [\"shop.model.Order.*\"]",
            [&none, &zero, &json!(1), &zero],
            "heki cannot judge 1 place(s) in the code its scopes reach",
        ),
        (
            "effect-boundaries",
            "EFF201",
            "scopes = [\"shop.model.*\"]\nforbid = [\"sleep\"]",
            [&none, &zero, &zero, &zero],
            "the code its scopes reach makes no call heki knows, with the rules and the per-file ignores of this run",
        ),
        (
            "invalidation",
            "MUT208",
            "targets = [\"shop.model.Order.status\"]\ninvalidators = [\"shop.web.api.save\"]\nallowed-writers = [\"shop.web.*\"]",
            [&none, &zero, &none, &zero],
            "no checked place uses the targets, with the rules and the per-file ignores of this run",
        ),
        (
            "readonly-returns",
            "MUT202",
            "producers = [\"shop.web.api.save\"]",
            [&none, &zero, &none, &zero],
            "no checked code calls its producers, with the rules and the per-file ignores of this run",
        ),
    ] {
        let table = format!("[[{kind}]]\nname = \"c\"\n{keys}\n");
        p.write("heki.toml", &table);
        assert_eq!(counted(&p).each_ref(), numbers_of, "{kind}");
        let told = format!("\n  {kind} `c` (heki.toml:1): {why}\n");
        assert!(text_of(&p).contains(&told), "{told}\n{}", text_of(&p));
        let ignored = inspected(&p, &["--ignore", rule]);
        assert_eq!(numbers(&ignored["contracts"][0]), nothing, "{kind}");
    }
    // A file whose per-file ignores name the rule is not counted.
    let api = "import time\n\nfrom shop.model import Order\n\n\ndef save(order: Order) -> dict[str, int]:\n    order.status = 'saved'\n    time.sleep(1)\n    return {}\n\n\ndef load(order: Order) -> dict[str, int]:\n    return save(order)\n";
    p.write("shop/web/api.py", api);
    for (table, rule, checked) in [
        (
            "[[effect-boundaries]]\nscopes = [\"shop.web.api.load\"]\nforbid = [\"sleep\"]\n",
            "EFF201",
            two,
        ),
        (
            "[[invalidation]]\ntargets = [\"shop.model.Order.status\"]\ninvalidators = [\"shop.web.api.load\"]\n",
            "MUT208",
            json!(1),
        ),
        (
            "[[readonly-returns]]\nproducers = [\"shop.web.api.save\"]\n",
            "MUT202",
            json!(1),
        ),
    ] {
        p.write("heki.toml", table);
        assert_eq!(counted(&p)[1], checked, "{rule}");
        let ignores = format!("{table}\n[lint.per-file-ignores]\n\"shop/web/*\" = [\"{rule}\"]\n");
        p.write("heki.toml", &ignores);
        assert_eq!(counted(&p)[1], zero, "{rule}");
    }
}

/// Bodies of functions a scope reaches: calls of the project and of others, writes and reads the
/// boundary names, and what heki cannot judge.
const REACHED: [&str; 12] = [
    "    time.sleep(1)\n",
    "    leaf()\n",
    "    order.status = 'x'\n",
    "    print(order.status)\n",
    "    order.close()\n    order.reset()\n",
    "    other.status = 'x'\n",
    "    other.run()\n    other.status = 'y'\n",
    "    made = Order()\n    made.status = 'x'\n",
    "    os.getenv('HOME')\n    leaf()\n    leaf()\n",
    "    for _ in range(3):\n        time.sleep(1)\n        print(other.status)\n",
    "    def inner() -> None:\n        order.status = 'x'\n        leaf()\n\n    inner()\n",
    "    with other:\n        order.finish()\n",
];

/// The checked places of an effect boundary are the calls its search meets, and the writes and
/// reads it names: those it reports when it forbids every call and allows none. A call of a
/// function without an effect heki knows (`os.getenv`) is one only where the boundary names it.
/// What it leaves open is what `unresolved = "report"` lists, and one place that several scopes
/// reach is one.
#[test]
fn the_places_of_an_effect_boundary_are_those_its_search_meets() {
    let mut all = [0, 0, 0];
    for seed in 0..10 {
        let p = Project::new("coverage_effects");
        p.write("app/__init__.py", "").write("app/model.py", MODEL);
        let mut next = Drawn(seed);
        let mut text =
            "import os\nimport time\n\nfrom app.model import Order\n\n\ndef leaf() -> None:\n    pass\n".to_owned();
        for f in (0..6).rev() {
            let bodies: Vec<&str> = (0..2).map(|_| REACHED[next.below(REACHED.len())]).collect();
            let calls = match next.below(3) {
                _ if f == 5 => String::new(),
                0 => format!("    f{}(order, other)\n", f + 1),
                _ => format!("    f{0}(order, other)\n    f{1}(order, other)\n", f + 1, 5),
            };
            text += &format!(
                "\n\ndef f{f}(order: Order, other) -> None:\n{}{calls}",
                bodies.concat()
            );
        }
        p.write("app/api.py", &text);
        let config = |scopes: &str, keys: &str| {
            p.write(
                "heki.toml",
                &format!("[[effect-boundaries]]\nname = \"guard\"\nscopes = [{scopes}]\nforbid-writes = [\"app.model.Order.*\"]\nforbid-reads = [\"app.model.Order.*\"]\n{keys}\n"),
            );
        };
        // One scope, so that the sites of its reports are distinct places.
        let one = "\"app.api.f0\"";
        config(one, "forbid-calls = [\"app.*\", \"time.sleep\"]");
        let checked = reported(&p, "EFF201");
        let keys = "forbid = [\"sleep\"]\nallow-calls = [\"app.api.leaf\"]\nallow-writes = [\"app.model.Order.status\"]";
        config(one, &format!("{keys}\nunresolved = \"report\""));
        let mut open = BTreeSet::new();
        for d in reports(&p, "EFF201") {
            for site in d["unresolved_sites"].as_array().into_iter().flatten() {
                open.insert(format!(
                    "{}:{}:{}",
                    site["path"], site["line"], site["column"]
                ));
            }
        }
        let told = counted(&p);
        config(one, keys);
        let broken = reported(&p, "EFF201");
        let expected = [
            Value::Null,
            json!(checked),
            json!(open.len()),
            json!(broken),
        ];
        assert_eq!(counted(&p), expected, "seed {seed}\n{text}");
        assert_eq!(told, expected, "seed {seed}\n{text}");
        // Another scope that reaches the same code adds its call alone.
        p.write("app/other.py", "from app import api\nfrom app.model import Order\n\n\ndef run(order: Order, other) -> None:\n    api.f1(order, other)\n    api.f0(order, other)\n");
        config("\"app.other.run\"", keys);
        let mut more = expected;
        more[1] = json!(checked + 2);
        assert_eq!(counted(&p), more, "seed {seed}\n{text}");
        for (sum, count) in all.iter_mut().zip([checked, open.len() as u64, broken]) {
            *sum += count;
        }
    }
    assert!(all.iter().all(|&sum| sum > 10), "{all:?}");
}

/// The one report on a function that changes its parameters counts each place that does.
#[test]
fn a_changed_parameter_counts_where_it_is_changed() {
    let p = Project::new("coverage_parameters");
    p.write(
        "app.py",
        "import time\n\n\ndef run(xs: list[int]) -> None:\n    xs.append(1)\n    xs.clear()\n    time.sleep(1)\n",
    )
    .write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"app.run\"]\nforbid = [\"mutates-params\"]\n",
    );
    assert_eq!(reports(&p, "EFF201").len(), 1);
    assert_eq!(counted(&p), [Value::Null, json!(3), json!(0), json!(2)]);
}

/// The checked places of an `invalidation` contract are the writes it reports when no code calls
/// an invalidator and nobody is exempt.
#[test]
fn the_places_of_an_invalidation_contract_are_the_writes_of_its_targets() {
    let mut all = [0, 0];
    for seed in 0..6 {
        let p = drawn("coverage_invalidation", seed);
        let config = |keys: &str| {
            p.write(
                "heki.toml",
                &format!("[[invalidation]]\nname = \"guard\"\ntargets = [\"app.model.Order.status\"]\n{keys}\n"),
            );
        };
        // Nothing calls it.
        config("invalidators = [\"app.model.Order.finish\"]");
        let checked = reported(&p, "MUT208");
        config("invalidators = [\"app.model.Order.close\"]\nallowed-writers = [\"app.m0.*\"]");
        let broken = reported(&p, "MUT208");
        let expected = [Value::Null, json!(checked), Value::Null, json!(broken)];
        assert_eq!(counted(&p), expected, "seed {seed}");
        for (sum, count) in all.iter_mut().zip([checked - broken, broken]) {
            *sum += count;
        }
    }
    assert!(all.iter().all(|&sum| sum > 10), "{all:?}");
    // Nothing judges the writes of a private helper nothing calls.
    let p = orders(
        "coverage_uncalled",
        "",
        &[(
            "shop/api.py",
            "from shop.model import Order\n\n\ndef _save(order: Order) -> None:\n    order.status = 'saved'\n",
        )],
    );
    p.write(
        "heki.toml",
        "[[invalidation]]\ntargets = [\"shop.model.Order.status\"]\ninvalidators = [\"shop.model.Order.sync\"]\n",
    );
    assert_eq!(counted(&p)[1], json!(0));
}

const ACCOUNT: &str = "\
import threading
from typing import TypeVar

T = TypeVar('T')


def find(kind: type[T], number: int) -> T:
    return kind()


class Account:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._balance = 0
        self.balance = 0

    @property
    def balance(self) -> int:
        return self._balance

    @balance.setter
    def balance(self, value: int) -> None:
        self._balance = value

    def pay(self) -> None:
        with self._lock:
            self._balance -= 1
        self.touch()

    def lose(self) -> None:
        self._balance -= 1

    def touch(self) -> None:
        print('changed')
";

/// Three assignments of the property, and one of the attribute on an object found by its class.
const DESK: &str = "\
from shop.account import Account, find


def open_all(account: Account) -> None:
    account.balance = 1
    account.balance = 2


def _reset(account: Account) -> None:
    account.balance = 0


def close(account: Account) -> None:
    _reset(account)


def fix() -> None:
    find(Account, 1)._balance = 3
";

/// A write or a read that holds the lock of its contract is checked, and one without it breaks the
/// contract too. An assignment of a property is a place of the contract its setter writes for,
/// whoever answers for it, and so is a change that an invalidator announces.
#[test]
fn a_lock_a_setter_and_an_invalidator_tie_a_place_to_the_contract() {
    let p = Project::new("coverage_accounts");
    p.write("shop/__init__.py", "")
        .write("shop/account.py", ACCOUNT)
        .write("shop/desk.py", DESK);
    let guard = "targets = [\"shop.account.Account._balance\"]";
    let lock = "guarded-by = \"shop.account.Account._lock\"";
    let touch = "invalidators = [\"shop.account.Account.touch\"]";
    for (kind, keys, code, [checked, violations]) in [
        // The setter answers for the assignments, or the code that makes them does.
        ("write-owners", "allowed-writers = []", "MUT201", [7, 4]),
        (
            "write-owners",
            "allowed-writers = [\"shop.account.*\"]",
            "MUT201",
            [7, 4],
        ),
        ("write-owners", lock, "MUT201", [7, 3]),
        ("read-owners", lock, "MUT203", [3, 2]),
        // A change of an object that a call gives needs no announcement.
        ("invalidation", touch, "MUT208", [3, 2]),
    ] {
        p.write("heki.toml", &format!("[[{kind}]]\n{guard}\n{keys}\n"));
        let [_, found, unresolved, broken] = counted(&p);
        let expected = [json!(checked), json!(violations)];
        assert_eq!([found, broken], expected, "{kind} {keys}");
        assert_eq!(reported(&p, code), violations, "{kind} {keys}");
        assert!(unresolved.as_u64().unwrap_or(0) == 0, "{kind} {keys}");
    }
    // A boundary also counts the calls of the code it judges, and one of them has an unknown callee.
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nscopes = [\"shop.desk.*\"]\nforbid-writes = [\"shop.account.Account._balance\"]\n",
    );
    assert_eq!(counted(&p), [Value::Null, json!(6), json!(1), json!(4)]);
    // A file for which the rule is off has no place of the contract.
    p.write(
        "heki.toml",
        &format!("[[write-owners]]\n{guard}\n{lock}\n\n[lint.per-file-ignores]\n\"shop/desk.py\" = [\"MUT201\"]\n"),
    );
    assert_eq!(counted(&p)[1], json!(3));
}

/// The checked places of a `readonly-returns` contract are the calls of its producers, as many
/// as it reports where each result is changed, and the changes it reports.
#[test]
fn the_places_of_a_readonly_contract_are_the_calls_of_its_producers() {
    // `@` is the change of the result.
    let functions = [
        "def f() -> None:\n    x = load()\n    print(x)@\n",
        "def f(flag: bool) -> dict[str, int]:\n    x = load()\n    if flag:\n        print(flag)@\n    return x\n",
        "def f(s: Settings) -> None:\n    x = s.table@\n",
        "def f() -> None:\n    x = load()@\n    y = load()\n    x = y@\n",
        "def f() -> None:\n    x = kept()@\n",
        "def f() -> None:\n    x = {'k': 1}@\n",
    ];
    let p = Project::new("coverage_readonly");
    p.write("app/__init__.py", "").write(
        "app/model.py",
        "TABLE = {'a': 1}\n\n\ndef load() -> dict[str, int]:\n    return TABLE\n\n\ndef kept() -> dict[str, int]:\n    return TABLE\n\n\nclass Settings:\n    @property\n    def table(self) -> dict[str, int]:\n        return TABLE\n",
    );
    p.write(
        "heki.toml",
        "[[readonly-returns]]\nname = \"guard\"\nproducers = [\"app.model.load\", \"app.model.Settings.table\"]\n",
    );
    for seed in 0..4 {
        let mut next = Drawn(seed);
        let drawn: Vec<(usize, usize)> = (0..12)
            .map(|_| (next.below(functions.len()), next.below(2)))
            .collect();
        let write = |changed: &dyn Fn(usize) -> bool| {
            for (m, &(f, change)) in drawn.iter().enumerate() {
                let change = if changed(change) {
                    "\n    x['k'] = 1"
                } else {
                    ""
                };
                let body = functions[f].replace('@', change);
                p.write(
                    &format!("app/m{m}.py"),
                    &format!("from app.model import Settings, kept, load\n\n\n{body}"),
                );
            }
        };
        write(&|_| true);
        let calls = reported(&p, "MUT202");
        assert!(calls > 4, "{calls}");
        write(&|_| false);
        let none = Value::Null;
        assert_eq!(
            counted(&p),
            [none.clone(), json!(calls), none.clone(), json!(0)]
        );
        write(&|change| change == 1);
        let broken = reported(&p, "MUT202");
        assert_eq!(
            counted(&p),
            [none.clone(), json!(calls + broken), none, json!(broken)],
            "seed {seed}"
        );
    }
}

#[test]
fn definitions_are_what_the_targets_name() {
    let p = Project::new("coverage_definitions");
    let model = "LIMIT = 1\nLIMITS = {}\n\n\nclass Base:\n    def __init__(self) -> None:\n        self._a = 1\n        self._b = 2\n\n    def run(self) -> None:\n        pass\n\n\nclass Child(Base):\n    def __init__(self) -> None:\n        super().__init__()\n        self._c = 3\n\n    def run(self) -> None:\n        pass\n\n\nclass Items(dict):\n    pass\n\n\nclass Other(Base):\n    pass\n\n\nclass Left:\n    def __init__(self) -> None:\n        self._d = 4\n\n\nclass Right:\n    def __init__(self) -> None:\n        self._d = 5\n\n\nclass Both(Left, Right):\n    pass\n\n\nclass Top:\n    val = 0\n\n\nclass First(Top):\n    val = 1\n\n\nclass Second(Top):\n    val = 2\n\n\nclass Third(First):\n    pass\n";
    let api = "import os\nimport sys\n\nimport app.model\nfrom app.model import First, Top\n\n\ndef f(top: Top, first: First) -> None:\n    os.environ = {}\n    app.model.LIMIT = 2\n    print(sys.argv)\n    top.extra = 1\n    first.extra = 2\n    sys.exit(1)\n";
    p.write("app/__init__.py", "")
        .write("app/model.py", model)
        .write("app/api.py", api);
    let cases = [
        // `_a` and `_b` of the base, `_c` of the subclass; an attribute two targets name once.
        (
            "write-owners",
            r#""app.model.Base._[!_]*", "app.model.Child._a""#,
            3,
        ),
        // Two classes inherit `_a`, which the base declares, whether a target names it or not.
        (
            "write-owners",
            r#""app.model.Child._a", "app.model.Other._a""#,
            1,
        ),
        (
            "write-owners",
            r#""app.model.Child._a", "app.model.Other._b""#,
            2,
        ),
        ("write-owners", r#""app.model.Left._d""#, 1),
        // Each class that declares it has its own, and a class below shares the nearest one.
        (
            "write-owners",
            r#""app.model.First.val", "app.model.Second.val""#,
            2,
        ),
        (
            "write-owners",
            r#""app.model.First.val", "app.model.Third.val""#,
            1,
        ),
        ("write-owners", r#""app.model.Top.val""#, 3),
        // No class declares it.
        ("write-owners", r#""app.model.Top.extra""#, 1),
        ("write-owners", r#""app.model.Base._a[\"k\"]""#, 1),
        ("write-owners", r#""app.model.Items[*]""#, 1),
        ("write-owners", r#""app.model.LIMIT""#, 1),
        ("write-owners", r#""app.model.LIMIT*""#, 2),
        (
            "write-owners",
            r#"{ modules = ["app.*"], names = ["LIMIT*"] }, "app.model""#,
            3,
        ),
        ("write-owners", r#""os.environ""#, 1),
        ("read-owners", r#""sys.argv", "app.model.Base._b""#, 2),
        ("call-owners", r#""app.model.Base.run""#, 2),
        ("call-owners", r#""app.model.Items""#, 1),
        ("call-owners", r#""sys.exit""#, 1),
    ];
    for (kind, targets, definitions) in cases {
        p.write(
            "heki.toml",
            &format!("[[{kind}]]\nname = \"c\"\ntargets = [{targets}]\n"),
        );
        assert_eq!(counted(&p)[0], json!(definitions), "{kind} {targets}");
    }
}

/// A module is a name of its package whatever characters its file name has.
#[test]
fn a_submodule_with_glob_characters_is_a_name_of_its_package() {
    let files = [
        ("pkg/__init__.py", ""),
        ("pkg/[slug].py", ""),
        (
            "use.py",
            "import pkg\n\n\ndef f() -> object:\n    return getattr(pkg, \"[slug]\")\n",
        ),
    ];
    let keys = "targets = [{ modules = [\"pkg\"], names = [\"*\"] }]";
    let p = guarded("coverage_slug", ("read-owners", keys), &files);
    assert_eq!(counted(&p), [json!(1), json!(1), json!(0), json!(1)]);
    let (_, out, err) = p.check(&[]);
    assert!(!err.contains("names no name"), "{out}{err}");
    // No entry can name it alone, so none is told to.
    p.write("pkg/slug].py", "").write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"c\"\nimporters = [\"pkg.slug\"]\nforbid-imports = [\"json\"]\n",
    );
    let (_, out, err) = p.check(&[]);
    assert!(err.contains("`pkg.slug`"), "{out}{err}");
    assert!(!err.contains("slug]"), "{out}{err}");
}

/// The definitions of a `call-owners` contract are those its rule matches a call against, under each
/// name the rule takes: a contract that checked a place names one.
#[test]
fn definitions_are_what_a_call_is_matched_against() {
    let files = [
        (
            "a/__init__.py",
            "import os\nfrom json import dumps\n\nfrom b import K, LIMIT, foo\nfrom b import foo as renamed\n\nother = foo\n",
        ),
        (
            "b.py",
            "LIMIT = 1\n\n\nclass Base:\n    def run(self) -> None:\n        pass\n\n\nclass K(Base):\n    pass\n\n\ndef foo() -> None:\n    pass\n\n\nbar = lambda: 1\n",
        ),
        ("empty.py", ""),
        (
            "use.py",
            "import a\nimport unittest\n\nfrom b import K\n\n\nclass Test(unittest.TestCase):\n    pass\n\n\ndef f(k: K) -> None:\n    k.run()\n    a.K()\n    a.foo()\n    a.other()\n    a.renamed()\n    a.dumps(1)\n\n    def inner() -> None:\n        pass\n\n    inner()\n",
        ),
    ];
    let bases = "references = \"calls-and-bases\"";
    let cases = [
        // Inherited, and under a name of another module.
        ("\"b.K.run\"", "", 1, true),
        ("\"a.foo\"", "", 1, true),
        ("\"a.other\"", "", 1, true),
        ("\"a.renamed\", \"a.foo\"", "", 1, true),
        ("\"a.K\"", "", 1, true),
        // `K` and `foo`, neither the module, the constant, nor the library's function.
        ("\"a.*\"", "", 2, true),
        // A class of a library that only a class statement names.
        ("\"unittest.TestCase\"", bases, 1, true),
        ("\"unittest.TestCase\"", "", 0, false),
        // Neither a module body nor a lambda is a definition.
        ("\"empty.*\"", "", 0, false),
        ("\"b.*\"", "", 4, true),
        ("\"use.*\"", "", 4, false),
        ("\"use.f.<locals>.inner\"", "", 1, true),
    ];
    for (targets, more, definitions, checks) in cases {
        let keys = format!("targets = [{targets}]\n{more}");
        let p = guarded("coverage_named", ("call-owners", &keys), &files);
        let [found, checked, ..] = counted(&p);
        assert_eq!(found, json!(definitions), "{keys}");
        assert_eq!(checked != json!(0), checks, "{keys}");
    }
}

#[test]
fn the_text_says_why_a_contract_checked_nothing() {
    let p = Project::new("coverage_why");
    p.write("app/__init__.py", "")
        .write("app/model.py", "class A:\n    x: int\n")
        .write(
            "app/dyn.py",
            "import importlib\n\nname = input()\nimportlib.import_module(name)\n",
        )
        .write(
            "app/skipped.py",
            "import json\n\nfrom app.model import A\n\n\ndef f(a: A) -> None:\n    a.x = 1\n",
        );
    let owner = |name: &str, target: &str| {
        format!("[[write-owners]]\nname = \"{name}\"\ntargets = [\"{target}\"]\n\n")
    };
    let imports = |name: &str, importers: &str, more: &str| {
        format!(
            "[[import-boundaries]]\nname = \"{name}\"\nimporters = [\"{importers}\"]\nforbid-imports = [\"json\"]\n{more}\n"
        )
    };
    let mut config = "[lint]\nunmatched-contract-entries = \"ignore\"\n\n".to_owned();
    config += &owner("unused", "app.model.A.x");
    config += &owner("gone", "app.model.A.gone");
    config += &imports("none", "app.gone", "");
    config += &imports("quiet", "app.skipped", "");
    config += "[lint.per-file-ignores]\n\"app/skipped.py\" = [\"MUT201\", \"IMP201\"]\n";
    p.write("heki.toml", &config);
    let out = text_of(&p);
    for line in [
        "write-owners `unused` (heki.toml:4): no checked place uses the targets, with the rules and the per-file ignores of this run",
        "write-owners `gone` (heki.toml:8): its targets name nothing in the analyzed files",
        "import-boundaries `none` (heki.toml:12): it judges no module of the analyzed files",
        "import-boundaries `quiet` (heki.toml:17): the modules it judges have no checked import, with the rules and the per-file ignores of this run",
    ] {
        assert!(out.contains(&format!("\n  {line}\n")), "{line}\n{out}");
    }
    p.write("app/dyn.py", "__import__(input())\n")
        .write("app/skipped.py", "")
        .write("heki.toml", &imports("dyn", "app.dyn", ""));
    let line = "import-boundaries `dyn` (heki.toml:1): 1 import(s) load a module heki cannot name";
    let out = text_of(&p);
    assert!(out.contains(&format!("\n  {line}\n")), "{out}");
    // The ones that checked nothing first, at most ten of them listed, twenty rows in a table.
    let mut config: String = (0..22)
        .map(|i| owner(&format!("c{i}"), "app.model.A.x"))
        .collect();
    config += &owner("written", "app.model.A.y");
    p.write("heki.toml", &config).write(
        "app/model.py",
        "class A:\n    x: int\n    y: int\n\n\ndef f(a: A) -> None:\n    a.y = 1\n",
    );
    let out = text_of(&p);
    let table = out.split("\n\n").nth(1).unwrap();
    assert!(!table.contains("written"), "{table}");
    assert!(
        table.ends_with("... and 3 more contract(s): `--output-format json` lists every contract")
    );
    let more = "\n  ... and 12 more: `checked_sites` is 0 in `--output-format json`\n";
    assert!(out.contains(more), "{out}");
}

/// What `per-file-ignores` turns off for a file is not checked there, and a module read by value
/// counts where the contract counts it.
#[test]
fn imports_are_counted_where_the_rule_runs() {
    let p = Project::new("coverage_import_files");
    p.write("app/__init__.py", "")
        .write("app/a.py", "import json\n")
        .write("app/b.py", "import json\n")
        .write(
            "app/c.py",
            "import app\nimport app._impl\n\n\ndef f(use) -> None:\n    use(app._impl)\n",
        )
        .write("app/_impl.py", "");
    let config = |more: &str| {
        format!(
            "[[import-boundaries]]\nname = \"c\"\nimporters = [\"app.*\"]\nforbid-imports = [\"json\"]\n{more}"
        )
    };
    p.write("heki.toml", &config(""));
    assert_eq!(counted(&p), [json!(5), json!(4), json!(0), json!(2)]);
    p.write("heki.toml", &config("module-reads = \"report\"\n"));
    assert_eq!(counted(&p)[1], json!(5));
    let ignored = "\n[lint.per-file-ignores]\n\"app/b.py\" = [\"IMP201\"]\n";
    p.write("heki.toml", &config(ignored));
    assert_eq!(counted(&p), [json!(5), json!(3), json!(0), json!(1)]);
}

/// The contracts of a table with a name are one row. What two of them find counts once: the state
/// of `org.b` has the attribute and the method of the state of `org.a`, and `org.common.api` is an
/// importer for two values of the name.
#[test]
fn what_two_values_of_a_name_share_counts_once() {
    let state = "class State:\n    value = 0\n\n    def close(self) -> None:\n        pass\n";
    let p = Project::new("coverage_names");
    p.write("org/a/model.py", state)
        .write("org/b/model.py", "from org.a.model import State as Base\n\n\nclass State(Base):\n    pass\n")
        .write("org/c/model.py", state)
        .write(
            "org/b/store.py",
            "from org.b.model import State\n\n\ndef use(state: State, other) -> None:\n    state.value = 1\n    print(state.value)\n    state.close()\n    other.value = 2\n    print(other.value)\n    other.close()\n",
        )
        .write("org/common/api.py", "import org.a.model\nimport org.b.model\n");
    // `org.{domain}.store` has no module of `org.a` and `org.c`: the entry names something for
    // one value.
    let owners = |kind: &str, attribute: &str, allowed: &str| {
        ["{domain}", "none.{domain}", "b"]
            .map(|domain| {
                format!(
                    "[[{kind}-owners]]\nname = \"{domain}\"\ntargets = [\"org.{domain}.model.State.{attribute}\"]\n"
                )
            })
            .concat()
            .replacen("]\n[[", &format!("]\n{allowed} = [\"org.{{domain}}.store.*\"]\n[["), 1)
    };
    let imports = "[[import-boundaries]]\nname = \"named\"\nimporters = [\"org.{domain}.*\", \"org.common.{domain}\"]\nforbid-imports = [\"org.a.*\"]\n\n[[import-boundaries]]\nname = \"plain\"\nimporters = [\"org.common.*\"]\nforbid-imports = [\"*\"]\n";
    p.write(
        "heki.toml",
        &[
            &owners("write", "value", "allowed-writers"),
            &owners("read", "value", "allowed-readers"),
            &owners("call", "close", "allowed-callers"),
            imports,
        ]
        .concat(),
    );
    let report = inspected(&p, &["--extend-select", "MUT205,MUT206,MUT207,IMP202"]);
    let contracts = report["contracts"].as_array().unwrap();
    let rows: Vec<[Value; 4]> = contracts.iter().map(numbers).collect();
    for owners in rows[..9].chunks(3) {
        assert_eq!(owners[0], [2, 1, 1, 1].map(Value::from), "{report:#}");
        assert_eq!(owners[1], [0, 0, 0, 0].map(Value::from), "{report:#}");
        assert_eq!(owners[2], [1, 1, 1, 1].map(Value::from), "{report:#}");
    }
    assert_eq!(rows[9], [5, 4, 0, 2].map(Value::from), "{report:#}");
    assert_eq!(rows[10], [1, 2, 0, 2].map(Value::from), "{report:#}");
    let entry = &contracts[0]["entries"][0];
    assert_eq!(entry["matches"], true, "{entry:#}");
}
