//! The `{name}` segments of the contract patterns end to end: a table with one stands for a
//! contract for each module at its place, and is one table in every report.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::BTreeSet;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let (code, out, err) = p.check(&[&["--output-format", "json"], args].concat());
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
}

/// What `heki check` says on stderr of the entries of the contracts.
fn warnings(p: &Project) -> Vec<String> {
    let (code, _, err) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{code}: {err}");
    (err.lines().filter(|line| line.contains(" entry `")))
        .map(str::to_owned)
        .collect()
}

/// `heki check` of the configuration `text`, which is an error: what it says.
fn error(p: &Project, text: &str) -> String {
    p.write("heki.toml", text);
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 2, "{text}\n{err}");
    err
}

const MODEL: &str = "\
import threading


class State:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.total = 0
        self.cache: dict[str, int] = {}


class Index:
    def refresh(self) -> None:
        self.at = 1


def load() -> dict[str, int]:
    return SHARED


SHARED: dict[str, int] = {}
";

/// The packages of the drawn project: the domains, whose modules are written alike, and two
/// modules beside them.
const DOMAINS: [&str; 4] = ["d00", "d01", "d02", "billing"];

/// A project where the code of each domain uses the state, the functions, and the modules of
/// domains drawn from `seed`, its own among them.
fn drawn(name: &str, seed: u64) -> Project {
    let p = Project::new(name);
    p.write("org/__init__.py", "").write("org/utils.py", "");
    let mut state = seed;
    let mut below = |n: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % n
    };
    for domain in DOMAINS {
        p.write(&format!("org/{domain}/__init__.py"), "")
            .write(&format!("org/{domain}/model.py"), MODEL)
            .write(
                &format!("org/{domain}/db.py"),
                "def run() -> int:\n    return 1\n",
            );
        for module in ["store", "api", "core"] {
            let mut text = String::new();
            let mut body = String::new();
            let mut imported = BTreeSet::new();
            for i in 0..4 {
                let of = DOMAINS[below(DOMAINS.len())];
                if imported.insert(of) {
                    text += &format!("import org.{of}.db\nimport org.{of}.model\n");
                }
                let act = [
                    "state.total = 1",
                    "print(state.cache)",
                    "state.total += 2",
                    "with state.lock:\n        state.total = len(state.cache)",
                ][below(4)];
                body += &format!(
                    "\n\ndef use_{i}(state: org.{of}.model.State, index: org.{of}.model.Index) -> None:\n    {act}\n    org.{of}.db.run()\n    org.{of}.model.load().clear()\n"
                );
                if below(2) == 0 {
                    body += "    index.refresh()\n";
                }
            }
            p.write(&format!("org/{domain}/{module}.py"), &(text + &body));
        }
    }
    p
}

/// One table of each kind that takes names. `NAME` ends the name of each.
const TABLES: [&str; 10] = [
    "[[write-owners]]
name = \"write-stateNAME\"
targets = [\"org.{domain}.model.State.total\"]
allowed-writers = [\"org.{domain}.store.*\"]
message = \"ask the store of {domain}\"
",
    "[[read-owners]]
name = \"read-stateNAME\"
targets = [{ classes = { modules = [\"org.{domain}.model\"], subclasses-of = [\"org.{domain}.model.State\"] }, attributes = \"cache\" }]
allowed-readers = [{ modules = [\"org.{domain}.{store,api}\"] }]
",
    "[[write-owners]]
name = \"write-lockedNAME\"
targets = [\"org.{domain}.model.State.total\"]
guarded-by = \"org.{domain}.model.State.lock\"
",
    "[[read-owners]]
name = \"read-lockedNAME\"
targets = [\"org.{domain}.model.State.cache\"]
guarded-by = \"org.{domain}.model.State.lock\"
",
    "[[call-owners]]
name = \"run-queriesNAME\"
targets = [\"org.{domain}.db.run\"]
allowed-callers = [\"org.{domain}.*\"]
",
    "[[invalidation]]
name = \"index-totalNAME\"
targets = [\"org.{domain}.model.State.total\"]
invalidators = [\"org.{domain}.model.Index.refresh\"]
allowed-writers = [\"org.{domain}.store.*\"]
",
    "[[effect-boundaries]]
name = \"core-writesNAME\"
scopes = [\"org.{domain}.core.*\"]
forbid-writes = [\"org.{domain}.model.State.*\"]
",
    "[[readonly-returns]]
name = \"sharedNAME\"
producers = [\"org.{domain}.model.load\"]
",
    "[[import-boundaries]]
name = \"apart-dbNAME\"
importers = [\"org.{domain}.core\"]
forbid-imports = [\"org.*.db\"]
allow-imports = [\"org.{domain}.db\"]
",
    "[[import-boundaries]]
name = \"stackNAME\"
layers = [\"org.{domain}.api\", { modules = [\"org.{domain}.store\", \"org.{domain}.core\"] }, \"org.{domain}.db\"]
",
];

/// Every key of the reports, but where the contract is, with the values of the names out of the
/// contracts' names: a target may start with one (`core-writes[d00]:org.d00.model.State.total`).
fn comparable(mut found: Vec<Value>) -> Vec<Value> {
    let of_table = |name: &str| match name.split_once('[') {
        Some((table, rest)) => format!("{table}{}", rest.split_once(']').unwrap().1),
        None => name.to_owned(),
    };
    for d in &mut found {
        d.as_object_mut().unwrap().remove("contract_locations");
        d["target"] = of_table(d["target"].as_str().unwrap()).into();
        for contract in d["contracts"].as_array_mut().into_iter().flatten() {
            contract["name"] = of_table(contract["name"].as_str().unwrap()).into();
        }
    }
    found
}

/// The oracle: a table with a name reports what the tables written by hand for each value do, in
/// all seven kinds.
#[test]
fn a_table_with_a_name_equals_the_tables_written_by_hand() {
    let lint = "[lint]\nunmatched-contract-entries = \"ignore\"\n";
    let named: String = TABLES.concat().replace("NAME", "");
    let hand: String = (TABLES.iter())
        .flat_map(|table| {
            ["billing", "d00", "d01", "d02", "utils"].map(|value| {
                (table.replace("{domain}", value)).replace("NAME", &format!("[{value}]"))
            })
        })
        .collect();
    let mut rules: BTreeSet<String> = BTreeSet::new();
    for seed in 0..6 {
        let p = drawn("names_by_hand", seed);
        p.write("heki.toml", &format!("{hand}{lint}"));
        let expected = comparable(diagnostics(&p, &[]));
        p.write("heki.toml", &format!("{named}{lint}"));
        let found = comparable(diagnostics(&p, &[]));
        for (named, by_hand) in found.iter().zip(&expected) {
            assert_eq!(named, by_hand, "seed {seed}");
        }
        assert_eq!(found.len(), expected.len(), "seed {seed}");
        rules.extend((expected.iter()).map(|d| d["rule_code"].as_str().unwrap().to_owned()));
    }
    let every = [
        "EFF201", "IMP201", "MUT201", "MUT202", "MUT203", "MUT204", "MUT208",
    ];
    assert!(every.iter().all(|r| rules.contains(*r)), "{rules:?}");
}

/// What a table with a name counts is what the tables written by hand count together: no two
/// domains share a class, a function, or a module.
#[test]
fn a_table_with_a_name_counts_what_the_tables_written_by_hand_do() {
    let numbers = |contract: &Value| {
        ["matched_definitions", "checked_sites", "violations"].map(|key| contract[key].as_u64())
    };
    let hand: String = (TABLES.iter())
        .flat_map(|table| DOMAINS.map(|value| table.replace("{domain}", value).replace("NAME", "")))
        .collect();
    for seed in 0..3 {
        let p = drawn("names_counted_by_hand", seed);
        p.write("heki.toml", &hand);
        let mut expected = vec![[None; 3]; TABLES.len()];
        for (i, contract) in summary(&p)["contracts"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let sum = &mut expected[i / DOMAINS.len()];
            for (sum, own) in sum.iter_mut().zip(numbers(contract)) {
                *sum = own.map(|own| sum.unwrap_or(0) + own);
            }
        }
        p.write("heki.toml", &TABLES.concat().replace("NAME", ""));
        let found = summary(&p);
        let found: Vec<_> = (found["contracts"].as_array().unwrap().iter())
            .map(numbers)
            .collect();
        assert_eq!(found, expected, "seed {seed}");
        assert!(
            expected[0].iter().all(|n| n.is_some_and(|n| n > 0)),
            "{expected:?}"
        );
    }
}

/// Each report as `path:line contract message`.
fn told(p: &Project) -> Vec<String> {
    let of = |d: &Value| {
        let names: Vec<&str> = (d["contracts"].as_array().into_iter().flatten())
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        format!(
            "{}:{} [{}] {}",
            d["path"].as_str().unwrap(),
            d["line"],
            names.join(", "),
            d["message"].as_str().unwrap()
        )
    };
    diagnostics(p, &[]).iter().map(of).collect()
}

const DOMAIN_STATE: &str = "[[write-owners]]
name = \"domain-state\"
targets = [\"org.{domain}.model.State.*\"]
allowed-writers = [\"org.{domain}.store.*\"]
";

/// A domain `name` whose store writes its own state, and the state of the domain `other`.
fn domain(p: &Project, name: &str, other: &str) {
    p.write(&format!("org/{name}/__init__.py"), "")
        .write(
            &format!("org/{name}/model.py"),
            "class State:\n    value = 0\n",
        )
        .write(
            &format!("org/{name}/store.py"),
            &format!(
                "from org.{name}.model import State\nfrom org.{other}.model import State as Other\n\n\ndef own(state: State) -> None:\n    state.value = 1\n\n\ndef cross(state: Other) -> None:\n    state.value = 1\n"
            ),
        );
}

/// Two domains, the first writing the state of the second.
fn two_domains(name: &str) -> Project {
    let p = Project::new(name);
    p.write("org/__init__.py", "").write("org/utils.py", "");
    domain(&p, "d00", "d01");
    domain(&p, "d01", "d01");
    p.write("heki.toml", DOMAIN_STATE);
    p
}

const CROSS_OF_D00: &str = "org/d00/store.py:10 [domain-state] `cross` writes `org.d01.model.State.value` (by attribute) outside the write owners of `domain-state[d01]`";

#[test]
fn a_write_from_another_domain_is_reported_with_the_value() {
    let p = two_domains("names_cross");
    let found = told(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with(CROSS_OF_D00), "{found:?}");
    assert_eq!(warnings(&p), [""; 0]);
    // The contract is one table, at one place.
    let [report] = &diagnostics(&p, &[])[..] else {
        panic!("one report");
    };
    let places = report["contract_locations"].as_array().unwrap();
    let at: Vec<(&Value, &str)> = (places.iter())
        .map(|p| (&p["line"], p["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        at,
        [
            (&1.into(), "write-owners contract `domain-state`"),
            (&3.into(), "`targets` entry `org.{domain}.model.State.*`"),
        ]
    );
}

/// Each pair of values that a module has is a contract, and no other pair.
#[test]
fn two_names_stand_for_the_pairs_the_modules_have() {
    let p = two_domains("names_pairs");
    p.write("org/d01/extra.py", "class State:\n    value = 0\n")
        .write(
            "org/d00/extra_user.py",
            "from org.d01.extra import State\n\n\ndef use(state: State) -> None:\n    state.value = 1\n",
        )
        .write(
            "heki.toml",
            "[[write-owners]]\nname = \"parts\"\ntargets = [\"org.{domain}.{part}.State.*\"]\nallowed-writers = [\"org.{domain}.store.*\"]\nmessage = \"{part} of {domain} is for its store, {not} others\"\n",
        );
    let found = told(&p);
    let labels: Vec<&str> = (found.iter())
        .map(|m| m.split("write owners of ").nth(1).unwrap())
        .collect();
    assert!(labels[0].starts_with("`parts[d01, extra]`"), "{found:?}");
    assert!(labels[1].starts_with("`parts[d01, model]`"), "{found:?}");
    assert_eq!(labels.len(), 2, "{found:?}");
    let help = diagnostics(&p, &[])[0]["help"].clone();
    assert_eq!(help, "extra of d01 is for its store, {not} others");
}

/// The alternatives keep their meaning beside a name, and a module named with a character of the
/// glob syntax is no value.
#[test]
fn alternatives_are_no_names() {
    let p = two_domains("names_alternatives");
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"org.{d00,d01}.model.State.*\"]\nallowed-writers = [\"org.{d00,d01}.store.own\"]\n",
    );
    let glob = told(&p);
    assert_eq!(glob.len(), 2, "{glob:?}");
    assert!(glob[0].contains("write owners of `w`"), "{glob:?}");
    p.write(
        "org/{{cookiecutter.x}}/model.py",
        "class State:\n    value = 0\n",
    )
    .write("heki.toml", DOMAIN_STATE);
    let found = told(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with(CROSS_OF_D00), "{found:?}");
}

/// A name with no value, in a part of a segment, after a glob, or in a kind that takes none.
#[test]
fn a_name_that_can_have_no_value_is_an_error() {
    let p = two_domains("names_errors");
    let err = error(
        &p,
        &DOMAIN_STATE.replace("org.{domain}.store", "org.{region}.store"),
    );
    assert!(
        err.contains(
            "`{region}` in `allowed-writers` of write-owners `domain-state`, whose `targets` do not hold it"
        ),
        "{err}"
    );
    assert!(err.contains("heki.toml:4:"), "{err}");
    assert!(
        err.contains("contracts/advanced/#one-contract-for-each-package"),
        "{err}"
    );
    for (from, to, message) in [
        (
            "State.*\"]",
            "State.*\", \"org.shared.State.*\"]",
            "`targets` entry `org.shared.State.*` of write-owners `domain-state` does not hold `{domain}`, as another entry does",
        ),
        (
            "org.{domain}.model",
            "org.{domain}_api.model",
            "`{domain}` in `org.{domain}_api.model.State.*` of write-owners `domain-state` is a part of a segment: a name stands for a whole one",
        ),
        (
            "org.{domain}.model",
            "*.{domain}.model",
            "`*` before `{domain}` in `*.{domain}.model.State.*`, in `targets` of write-owners `domain-state`: the segments before a name are written out",
        ),
        (
            "org.{domain}.store",
            "*.{domain}.store",
            "`*` before `{domain}` in `*.{domain}.store.*`, in `allowed-writers` of write-owners `domain-state`: the segments before a name are written out",
        ),
    ] {
        let err = error(&p, &DOMAIN_STATE.replacen(from, to, 1));
        assert!(err.contains(message), "{err}");
    }
    let err = error(
        &p,
        "[[walk-mirrors]]\nname = \"same\"\nhome = \"org.d00.store.own\"\nmirrors = [\"org.{domain}.store.own\"]\n",
    );
    assert!(err.contains("`{domain}` in walk-mirrors `same`"), "{err}");
    // A pattern that is wrong for every value is an error before the names have one.
    for targets in ["org.{domain}.State.[a", "gone.{domain}.State.[a"] {
        let table = format!(
            "[[invalidation]]\nname = \"bad\"\ntargets = [\"{targets}\"]\ninvalidators = [\"org.d00.store.own\"]\n"
        );
        let err = error(&p, &table);
        assert!(
            err.contains("invalid glob `[a` in invalidation.targets"),
            "{err}"
        );
    }
}

/// Both limits: the values of one table, and the bits of the `invalidation` contracts, whose
/// error says that a name makes them.
#[test]
fn too_many_values_are_an_error() {
    let p = Project::new("names_many");
    for i in 0..257 {
        p.write(&format!("org/m{i}.py"), "class State:\n    value = 0\n");
    }
    let table = |kind: &str, extra: &str| {
        format!(
            "[[{kind}]]\nname = \"every-module\"\ntargets = [\"org.{{module}}.State.*\"]\n{extra}"
        )
    };
    let err = error(&p, &table("write-owners", ""));
    assert!(
        err.contains("`{module}` of write-owners `every-module` stands for 257 values in the analyzed files, more than 256"),
        "{err}"
    );
    std::fs::remove_file(p.dir.join("org/m256.py")).unwrap();
    let err = error(
        &p,
        &table(
            "invalidation",
            "invalidators = [\"org.{module}.refresh\"]\n",
        ),
    );
    assert!(
        err.contains("256 `invalidation` contracts, with one for each value of `{module}`; at most 64 are supported"),
        "{err}"
    );
}

/// An entry with a name is one entry: it names nothing, or allows nothing, when it does for no
/// value, and is told once, as it is written.
#[test]
fn an_entry_is_told_once_for_every_value() {
    let p = two_domains("names_entries");
    let table = "[[write-owners]]
name = \"domain-state\"
targets = [\"org.{domain}.model.State.*\"]
allowed-writers = [
    \"org.{domain}.store.own\",
    \"org.{domain}.store.{own,gone}\",
    \"org.{domain}.stoer.*\",
]
unused-allowances = \"warning\"
";
    p.write("heki.toml", table);
    // `own` of every domain is used, and no domain has the others.
    let found = warnings(&p);
    let of = |entry: &str| -> Vec<&String> {
        (found.iter())
            .filter(|w| w.contains(&format!("entry `{entry}`")))
            .collect()
    };
    let gone = of("org.{domain}.store.{own,gone}");
    assert!(
        gone.len() == 1
            && gone[0].contains(
                "lists `org.{domain}.store.gone`, which names nothing for any value of `{domain}` (for `d00`: names no "
            ),
        "{found:?}"
    );
    let stoer = of("org.{domain}.stoer.*");
    assert!(
        stoer.iter().all(|w| w.contains("domain-state`")) && !stoer.is_empty(),
        "{found:?}"
    );
    assert!(of("org.{domain}.store.own").is_empty(), "{found:?}");
    assert!(
        !found.iter().any(|w| w.contains("entry `org.d")),
        "{found:?}"
    );
    // One domain with the module is enough.
    p.write("org/d01/stoer.py", "def f() -> None: ...\n");
    let found = warnings(&p);
    assert!(
        !(found.iter()).any(|w| w.contains("stoer") && w.contains("names no")),
        "{found:?}"
    );
}

/// The layers and the packages named alone of a table with a name are told once, the layers with
/// the first module that two of them name.
#[test]
fn a_package_named_alone_is_told_once() {
    let p = two_domains("names_alone");
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"stack\"\nlayers = [\"org.{domain}.store\", \"org.{domain}\", \"org.{domain}.*\"]\n",
    );
    let found = warnings(&p);
    let twice: Vec<&String> = (found.iter())
        .filter(|w| w.contains("which the layer"))
        .collect();
    assert_eq!(twice.len(), 2, "{found:?}");
    for (told, layer) in twice.iter().zip(["org.d00", "org.d00.store"]) {
        let words = format!(
            "`org.{{domain}}.*` of import-boundaries `stack` (from heki.toml:3; contract at heki.toml:1) names `{layer}`, which the layer `{layer}` holds already"
        );
        assert!(told.contains(&words), "{found:?}");
    }
}

/// The table `apart` with the lists `keys`, the table with the name as `written`, or with each entry
/// that holds it written out for the `values` a project has.
fn apart(keys: &[(&str, &[&str])], values: Option<&[&str]>) -> String {
    let mut text = "[[import-boundaries]]\nname = \"apart\"\n".to_owned();
    for (key, entries) in keys {
        let written = entries.iter().flat_map(|entry| match values {
            Some(values) if entry.contains("{domain}") => (values.iter())
                .map(|value| entry.replace("{domain}", value))
                .collect(),
            _ => vec![(*entry).to_owned()],
        });
        let written: Vec<String> = written.collect();
        text += &format!("{key} = [{}]\n", written.join(", "));
    }
    text
}

/// The oracle: each value of a name in `independent` is an entry of the one table, and in its
/// `allow-imports` and `exclude`, as if they were written by hand. An entry without the name is one
/// more.
#[test]
fn a_name_in_independent_equals_the_entries_written_by_hand() {
    let every: &[(&str, &[&str])] = &[
        ("independent", &["\"org.{domain}.*\""]),
        ("allow-imports", &["\"org.{domain}.model\""]),
    ];
    let parts: &[(&str, &[&str])] = &[
        (
            "independent",
            &[
                "\"org.{domain}.core\"",
                "{ modules = [\"org.{domain}.model\", \"org.{domain}.store\"] }",
                "\"jobs.*\"",
            ],
        ),
        (
            "allow-imports",
            &[
                "\"org.d00.*\"",
                "\"org.{domain}.core\"",
                "\"org.{domain}.model.State\"",
            ],
        ),
        (
            "exclude",
            &[
                "{ importer = \"org.{domain}.store\", imported = \"org.*.model\" }",
                "\"org.{domain}.db\"",
            ],
        ),
    ];
    let modes = [
        "",
        "reach = \"all\"\nunresolved = \"report\"\n",
        "reach = \"import-time\"\nunused-allowances = \"warning\"\n",
    ];
    let values: &[&str] = &["billing", "d00", "d01", "d02", "utils"];
    let lint = "[lint]\nunmatched-contract-entries = \"ignore\"\n";
    let numbers = |p: &Project| {
        let mut table = summary(p)["contracts"][0].clone();
        let numbers = [
            "matched_definitions",
            "checked_sites",
            "unresolved_sites",
            "violations",
            "in_no_layer",
        ];
        numbers.map(|key| table[key].take())
    };
    for (keys, mode, seed) in [
        (every, modes[0], 0),
        (every, modes[1], 1),
        (every, modes[2], 2),
        (parts, modes[0], 3),
        (parts, modes[1], 4),
        (parts, modes[2], 5),
    ] {
        let p = drawn("names_independent_by_hand", seed);
        p.write("jobs/run.py", "import org.d02.core\nimport org.d01.db\n")
            .write(
                "org/d00/api.py",
                "import importlib\nimport jobs.run\nfrom org.d01.model import State\n\n\ndef load(name: str) -> None:\n    importlib.import_module(f\"org.{name}\")\n",
            );
        let mut said = Vec::new();
        for values in [Some(values), None] {
            p.write("heki.toml", &format!("{}{mode}{lint}", apart(keys, values)));
            said.push((comparable(diagnostics(&p, &[])), numbers(&p)));
        }
        let (named, by_hand) = (&said[1], &said[0]);
        for (named, by_hand) in named.0.iter().zip(&by_hand.0) {
            assert_eq!(named, by_hand, "{keys:?} {mode}");
        }
        assert_eq!(named.0.len(), by_hand.0.len(), "{keys:?} {mode}");
        assert_eq!(named.1, by_hand.1, "{keys:?} {mode}");
        assert!(named.0.len() > 3, "{keys:?} {mode}: {named:?}");
    }
}

/// The entries that a name in `independent` stands for are one entry to the reader: a report, its
/// places, and what is told of the entries name the table and the entry as written. A project with
/// one domain has nothing to hold apart.
#[test]
fn a_name_in_independent_is_one_entry_of_one_table() {
    let p = Project::new("names_independent");
    let modules = [
        ("api.py", "import org.a.db\nimport org.a.open\n"),
        ("db.py", ""),
        ("open.py", ""),
    ];
    packages(&p, &["a"], &modules);
    let table = "[[import-boundaries]]
name = \"apart\"
independent = [\"jobs\", \"org.{domain}.*\"]
allow-imports = [\"org.{domain}.gone\", \"org.{domain}.open\", \"jobs\"]
unused-allowances = \"warning\"
message = \"ask {domain}\"
";
    p.write("jobs.py", "").write(
        "heki.toml",
        &table.replace("\"jobs\", \"org.{domain}.*\"", "\"org.{domain}.*\""),
    );
    assert_eq!(told(&p), [""; 0]);
    packages(&p, &["b"], &modules);
    p.write("jobs.py", "import org.b.db\n")
        .write("heki.toml", table);
    assert_eq!(
        told(&p),
        [
            "jobs.py:1 [apart] `<module>` imports `org.b.db` while `jobs` loads, in `org.b.*`, which is independent of `jobs`, a forbidden import of `apart`",
            "org/b/api.py:1 [apart] `<module>` imports `org.a.db` while `org.b.api` loads, in `org.a.*`, which is independent of `org.b.*`, a forbidden import of `apart`",
        ]
    );
    let found = diagnostics(&p, &[]);
    for report in &found {
        let places = report["contract_locations"].as_array().unwrap();
        let at: Vec<(&Value, &str)> = (places.iter())
            .map(|p| (&p["line"], p["message"].as_str().unwrap()))
            .collect();
        assert_eq!(
            at,
            [
                (&1.into(), "import-boundaries contract `apart`"),
                (&3.into(), "`independent` entry `org.{domain}.*`"),
            ]
        );
    }
    assert_eq!(found[1]["help"], "ask b");
    let (_, _, err) = p.check(&[]);
    for (entry, says) in [
        ("org.{domain}.gone", "names no module"),
        ("jobs", "allowed no access"),
    ] {
        let of_entry = |line: &&str| line.contains(&format!("`allow-imports` entry `{entry}`"));
        let of_entry: Vec<&str> = err.lines().filter(of_entry).collect();
        assert!(of_entry[0].contains(says), "{err}");
        assert!(!err.contains("entry `org.{domain}.open`"), "{err}");
    }
    let apart = &summary(&p)["contracts"][0];
    assert_eq!(
        apart["independent"],
        serde_json::json!([
            { "entry": "jobs", "modules": 1 },
            { "entry": "org.{domain}.*", "modules": 8 },
        ]),
        "{apart:#}"
    );
    assert_eq!(apart["violations"], 2, "{apart:#}");
}

/// One entry has nothing to be apart from, so an import heki cannot name breaks nothing there. A
/// name may have one value so far, in `independent` alone: `layers` are two or more as written.
#[test]
fn one_entry_is_independent_of_nothing() {
    let p = Project::new("names_one_entry");
    let load = [(
        "open.py",
        "def load(name: str) -> object:\n    return __import__(name)\n",
    )];
    let list = |key: &str| {
        format!(
            "[[import-boundaries]]\nname = \"apart\"\n{key} = [\"org.{{domain}}.*\"]\nunresolved = \"report\"\n"
        )
    };
    p.write("heki.toml", &list("independent"));
    packages(&p, &["a"], &load);
    assert_eq!(told(&p), [""; 0]);
    packages(&p, &["b"], &load);
    assert_eq!(told(&p).len(), 2);
    let said = error(&p, &list("layers"));
    assert!(said.contains("list two layers or more"), "{said}");
}

/// A module that two of the entries name, also two that a name stands for, is an error, told once;
/// and so is an entry that holds only some of the names.
#[test]
fn independent_entries_with_a_name_share_no_module() {
    let p = Project::new("names_independent_twice");
    packages(&p, &["a", "b"], &[("api.py", "")]);
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"apart\"\nindependent = [\"org.{domain}.*\", \"org.b.api\"]\n",
    );
    let found = warnings(&p);
    let [twice] = &found[..] else {
        panic!("{found:?}");
    };
    assert!(
        twice.contains("`independent` entry `org.{domain}.*` of import-boundaries `apart` (from heki.toml:3; contract at heki.toml:1) names `org.b.api`, which the entry `org.b.api` holds already"),
        "{found:?}"
    );
    let said = error(
        &p,
        "[[import-boundaries]]\nname = \"apart\"\nindependent = [\"org.{domain}.{part}\", \"jobs.{domain}\"]\n",
    );
    let words = "`independent` entry `jobs.{domain}` of import-boundaries `apart` does not hold `{part}`, as another entry does";
    assert!(said.contains(words), "{said}");
}

/// Walks that reach their budget are of one table, whichever of its values they start in: one
/// warning counts the importers of all of them.
#[test]
fn values_whose_walks_stop_early_warn_once() {
    let p = Project::new("names_budget");
    p.write("top.py", "");
    let (importers, chain) = (400, 500);
    for m in 0..chain {
        let next = match m + 1 < chain {
            true => format!("import free.m{}\n", m + 1),
            false => "import top\n".to_owned(),
        };
        p.write(&format!("free/m{m}.py"), &next);
    }
    for m in 0..importers {
        p.write(&format!("org/a/m{m}.py"), "import free.m0\n")
            .write(&format!("org/b/m{m}.py"), "import free.m0\n");
    }
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"no-top\"\nimporters = [\"org.{domain}.*\"]\nforbid-imports = [\"top\"]\nreach = \"all\"\n",
    );
    let (code, _, err) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(err.matches("before its walks").count(), 1, "{err}");
    let warning = "the `import-boundaries` contract `no-top` judged 662 of its 800 importers \
                   before its walks reached their budget: the 138 left (`org.a.m397`, ";
    assert!(err.contains(warning), "{err}");
}

/// A new domain is guarded by itself: its reports are new, also where the table is recorded, and
/// the recorded ones stay.
#[test]
fn a_new_domain_has_its_own_contract() {
    let p = two_domains("names_new_domain");
    let baseline = ["--baseline", "b.toml"];
    let (code, out, err) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let recorded = p.read("b.toml");
    assert!(recorded.contains("domain-state"), "{recorded}");
    assert_eq!(diagnostics(&p, &baseline).len(), 0);
    domain(&p, "d02", "d00");
    let found = diagnostics(&p, &baseline);
    assert_eq!(found.len(), 1, "{found:?}");
    let message = found[0]["message"].as_str().unwrap();
    assert!(message.contains("`domain-state[d00]`"), "{message}");
    assert_eq!(found[0]["path"], "org/d02/store.py");
    // The baseline knows the table, so its name records nothing of a new domain.
    let (code, out, err) = p.check(&[
        "--baseline",
        "b.toml",
        "--update-baseline",
        "--record-contract",
        "domain-state",
    ]);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(
        err.contains("entries that are or may be of `domain-state` already"),
        "{err}"
    );
    assert_eq!(p.read("b.toml"), recorded);
    // Nobody may write the state of a domain without a store, which is no warning.
    p.write("org/d03/model.py", "class State:\n    value = 0\n")
        .write(
            "org/d03/api.py",
            "from org.d03.model import State\n\n\ndef own(state: State) -> None:\n    state.value = 1\n",
        );
    let found = diagnostics(&p, &baseline);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(warnings(&p), [""; 0]);
}

/// The defaults tables and the groups are written out before the names have values.
#[test]
fn defaults_and_groups_hold_names() {
    let p = two_domains("names_defaults");
    p.write(
        "heki.toml",
        "[write-owners-defaults]\nallowed-writers = [\"@stores\", \"org.{domain}.gone.*\"]\n\n[groups]\nstores = [\"org.{domain}.store.*\"]\n\n[[write-owners]]\nname = \"domain-state\"\ntargets = [\"org.{domain}.model.State.*\"]\n",
    );
    let found = told(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with(CROSS_OF_D00), "{found:?}");
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains(
            "`allowed-writers` entry `org.{domain}.gone.*` of write-owners `domain-state`"
        ),
        "{found:?}"
    );
}

/// A table with a name is one row of the summary, its counts over every value.
#[test]
fn the_summary_has_one_row_for_a_table() {
    let p = two_domains("names_summary");
    p.write(
        "heki.toml",
        &format!(
            "{DOMAIN_STATE}\n[[import-boundaries]]\nname = \"stack\"\nlayers = [\"org.{{domain}}.store\", \"org.{{domain}}.model\"]\n"
        ),
    );
    let run = ["inspect", "--contracts", "--output-format", "json"];
    let (code, out, err) = p.heki(&run);
    assert_eq!(code, 0, "{out}\n{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["total"]["tables"], 2, "{report:#}");
    let [state, stack] = &report["contracts"].as_array().unwrap()[..] else {
        panic!("{report:#}");
    };
    assert_eq!(state["name"], "domain-state");
    let entries = state["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{state:#}");
    assert_eq!(entries[0]["entry"], "org.{domain}.store.*");
    assert_eq!(
        (&entries[0]["used"], &entries[0]["matches"]),
        (&true.into(), &true.into()),
        "{state:#}"
    );
    assert_eq!(entries[0]["granularity"], "module");
    let layers = stack["layers"].as_array().unwrap();
    assert_eq!(layers[0]["entry"], "org.{domain}.store");
    assert_eq!(layers[0]["modules"], 2);
    assert_eq!(stack["in_no_layer"]["modules"], 4, "{stack:#}");
}

/// The summary says which contracts a table with names stands for: every value in the JSON, the
/// first three in the text. A table without a name has none.
#[test]
fn the_summary_lists_the_values_of_the_names() {
    let p = two_domains("names_instances");
    p.write("org/billing.py", "");
    let table = |name: &str, targets: &str| {
        format!(
            "[[write-owners]]\nname = \"{name}\"\ntargets = [\"{targets}\"]\nallowed-writers = []\n"
        )
    };
    p.write(
        "heki.toml",
        &[
            table("each", "org.{domain}.model.State.*"),
            table("pairs", "org.{domain}.{part}.State.*"),
            table("one", "org.d00.{part}.State.*"),
            table("plain", "org.d00.model.State.*"),
        ]
        .concat(),
    );
    let report = summary(&p);
    let [each, pairs, one, plain] = &report["contracts"].as_array().unwrap()[..] else {
        panic!("{report:#}");
    };
    assert_eq!(each["names"], serde_json::json!(["domain"]));
    let values = |values: Value| serde_json::json!({ "values": values });
    assert_eq!(
        each["instances"],
        ["billing", "d00", "d01", "utils"]
            .map(|domain| values(serde_json::json!({ "domain": domain })))
            .into_iter()
            .collect::<Value>()
    );
    assert_eq!(pairs["names"], serde_json::json!(["domain", "part"]));
    assert_eq!(
        pairs["instances"],
        [
            ("d00", "model"),
            ("d00", "store"),
            ("d01", "model"),
            ("d01", "store")
        ]
        .map(|(domain, part)| values(serde_json::json!({ "domain": domain, "part": part })))
        .into_iter()
        .collect::<Value>()
    );
    assert_eq!(one["instances"].as_array().unwrap().len(), 2, "{one:#}");
    for key in ["names", "instances"] {
        assert!(plain.get(key).is_none(), "{plain:#}");
    }
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!(code, 0, "{out}\n{err}");
    let told: Vec<&str> = out.lines().filter(|l| l.contains(", for each ")).collect();
    assert_eq!(
        told,
        [
            "write-owners `each`, for each `domain` (4): billing, d00, d01, ... and 1 more",
            "write-owners `pairs`, for each `domain`, `part` (4): [d00, model], [d00, store], [d01, model], ... and 1 more",
            "write-owners `one`, for each `part` (2): model, store",
        ]
    );
}

/// `heki inspect` of a function lists a table once, with what it is to the contract of any value:
/// a writer the one allows, and reported by the other, or by the table where heki cannot tell.
#[test]
fn a_function_has_the_roles_of_every_value() {
    let p = two_domains("names_roles");
    p.write(
        "org/loose.py",
        "def put(state) -> None:\n    state.value = 1\n",
    );
    for (function, roles) in [
        ("org.d00.store.cross", &["allowed-writer", "reported"][..]),
        ("org.loose.put", &["reported"]),
    ] {
        let (code, out, err) = p.heki(&["inspect", function, "--output-format", "json"]);
        assert_eq!(code, 0, "{out}\n{err}");
        let report: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            report["contracts"],
            serde_json::json!([{"kind": "write-owners", "name": "domain-state", "roles": roles}]),
            "{report:#}"
        );
    }
}

/// Under `unresolved = "report"` each value judges an access on an object of unknown class, and
/// one access is one report of the table.
#[test]
fn an_access_of_unknown_class_is_one_report() {
    let p = two_domains("names_unresolved");
    p.write(
        "org/loose.py",
        "def put(state) -> None:\n    state.value = 1\n",
    );
    p.write(
        "heki.toml",
        &format!("{DOMAIN_STATE}unresolved = \"report\"\n"),
    );
    let found: Vec<Value> = (diagnostics(&p, &[]).into_iter())
        .filter(|d| d["rule_code"] == "MUT205")
        .collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0]["contracts"],
        serde_json::json!([{"kind": "write-owners", "name": "domain-state"}])
    );
}

/// A report of no one value of a name, of an access on an object of unknown class or of an import by
/// an entry without the name, does what the table says of its reports.
#[test]
fn a_report_of_a_whole_table_does_what_the_table_says() {
    let p = Project::new("names_whole_table");
    p.write("org/__init__.py", "");
    domain(&p, "d00", "d00");
    domain(&p, "d01", "d01");
    p.write(
        "tests/test_loose.py",
        "import org.d01.model\n\n\ndef put(state) -> None:\n    state.value = 1\n",
    );
    let apart = "[[import-boundaries]]\nname = \"apart\"\nindependent = [\"tests.*\", \"org.{domain}.*\"]\n";
    let said =
        "fail = false\nbaseline = \"never\"\ntest-message = \"use the fixture of {domain}\"\n";
    for (keys, says, baseline) in [("", false, "all.toml"), (said, true, "none.toml")] {
        let text = format!("{DOMAIN_STATE}unresolved = \"report\"\n{keys}\n{apart}{keys}");
        p.write("heki.toml", &text);
        let of_tests = diagnostics(&p, &[]);
        let rules: BTreeSet<&str> = (of_tests.iter())
            .map(|d| d["rule_code"].as_str().unwrap())
            .collect();
        assert_eq!(rules, BTreeSet::from(["IMP201", "MUT205"]), "{of_tests:#?}");
        for d in &of_tests {
            assert_eq!(d["help"] == "use the fixture of {domain}", says, "{d:#}");
        }
        assert_eq!(p.heki(&["check"]).0, i32::from(!says));
        let (code, _, err) = p.check(&["--baseline", baseline, "--update-baseline"]);
        assert_eq!(code, 0, "{err}");
        let recorded = std::fs::read_to_string(p.dir.join(baseline)).unwrap_or_default();
        for rule in rules {
            assert_eq!(recorded.contains(rule), !says, "{rule}: {recorded}");
        }
    }
}

/// A project of [`DOMAINS`] whose shared code and whose stores and jobs use the objects of a domain
/// without a type: in functions of their own, and in helpers that several of them call.
fn untyped(name: &str, seed: u64) -> Project {
    let p = Project::new(name);
    let mut state = seed;
    let mut below = |n: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % n
    };
    let acts = [
        "thing.total = 1",
        "print(thing.cache)",
        "thing.refresh()",
        "thing.reload()",
    ];
    let model = MODEL.replace(
        "        self.at = 1\n",
        "        self.at = 1\n\n    def reload(self) -> None:\n        self.refresh()\n",
    );
    let mut texts: Vec<(String, String)> = Vec::new();
    for domain in DOMAINS {
        p.write(&format!("org/{domain}/model.py"), &model);
        for module in ["store", "jobs"] {
            let imports = format!("import org.{domain}.model\nimport org.shared.tools\n");
            texts.push((format!("org/{domain}/{module}"), imports));
        }
    }
    let mut tools = String::new();
    for i in 0..12 {
        let act = acts[below(acts.len())];
        tools += &format!("\n\ndef tool_{i}(thing) -> None:\n    {act}\n");
        for (path, text) in &mut texts {
            let own = path.split('/').nth(1).unwrap();
            let class = ["State", "Index"][usize::from(act.contains("()"))];
            // The first tools are of the stores alone, the next of the jobs too, and nobody calls
            // the last ones.
            let calls = match i {
                0..5 => path.ends_with("store"),
                5..10 => true,
                _ => false,
            };
            if calls && below(3) > 0 {
                let typed = ["", &format!(": org.{own}.model.{class}")][below(2)].to_owned();
                *text += &format!(
                    "\n\ndef use_{i}(thing{typed}) -> None:\n    org.shared.tools.tool_{i}(thing)\n"
                );
            } else if below(4) == 0 {
                *text += &format!("\n\ndef own_{i}(thing) -> None:\n    {act}\n");
            }
        }
    }
    p.write("org/shared/tools.py", &tools);
    for (path, text) in texts {
        p.write(&format!("{path}.py"), &text);
    }
    p
}

/// The oracle: on objects of unknown class a table with a name reports what the table with a glob
/// in its place does. Two values of the name that have an attribute are not two owners of it, and
/// what one of them allows is allowed.
#[test]
fn an_object_of_unknown_class_is_judged_as_by_the_table_with_a_glob() {
    let table = |keys: &str| {
        let of = |kind: &str, who: &str, targets: &str, more: &str| {
            let keys = keys.replace("WHO", who);
            format!(
                "[[{kind}]]\nname = \"{who}\"\ntargets = [{targets}]\n{keys}{more}\nmessage = \"ask {{domain}}\"\n"
            )
        };
        let calls = "\"org.{domain}.model.Index.refresh\", { modules = [\"org.{domain}.model\"], names = [\"Index.reload\"] }";
        [
            of(
                "write-owners",
                "writers",
                "\"org.{domain}.model.State.total\"",
                "",
            ),
            of(
                "read-owners",
                "readers",
                "\"org.{domain}.model.State.{cache,gone}\"",
                "",
            ),
            of("call-owners", "callers", calls, ""),
            of(
                "call-owners",
                "callers",
                calls,
                "\ntargets-call-each-other = \"report\"",
            )
            .replace("name = \"callers\"", "name = \"each\""),
        ]
        .concat()
    };
    let lint = "[lint]\nunmatched-contract-entries = \"ignore\"\n";
    let mut rules: BTreeSet<String> = BTreeSet::new();
    for (seed, keys) in [
        (0, "allowed-WHO = [\"org.{domain}.store.*\"]"),
        (
            1,
            "allowed-WHO = [\"org.gone.*\", { modules = [\"org.{domain}.store\"] }]",
        ),
        (
            2,
            "forbidden-WHO = [\"org.{domain}.jobs.*\", \"org.shared.*\"]",
        ),
        (
            3,
            "allowed-WHO = [\"org.{domain}.store.*\"]\nattribution = \"lexical\"",
        ),
    ] {
        let p = untyped("names_unique", seed);
        let named = table(keys);
        let found = ["org.*.", "org.{domain}."].map(|package| {
            p.write(
                "heki.toml",
                &format!("{}{lint}", named.replace("org.{domain}.", package)),
            );
            let mut found = comparable(diagnostics(&p, &[]));
            found.retain(|d| {
                ["MUT205", "MUT206", "MUT207"].contains(&d["rule_code"].as_str().unwrap())
            });
            for d in &mut found {
                // The help names functions that the contract the report is of allows, and the
                // message the targets that the access may be of.
                d.as_object_mut().unwrap().remove("allowed_examples");
                let help = d["help"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned();
                d["help"] = help.into();
                let message = d["message"].as_str().unwrap();
                let (says, _) = message.split_once(": heki cannot tell").unwrap();
                d["message"] = says.to_owned().into();
            }
            found
        });
        for (named, by_glob) in found[1].iter().zip(&found[0]) {
            assert_eq!(named, by_glob, "{keys}");
        }
        assert_eq!(found[1].len(), found[0].len(), "{keys}");
        rules.extend((found[0].iter()).map(|d| d["rule_code"].as_str().unwrap().to_owned()));
    }
    assert_eq!(Vec::from_iter(rules), ["MUT205", "MUT206", "MUT207"]);
}

/// An attribute that the class of one value alone has is its own: a write of it from the module of
/// another value is reported, by the contract of the value. The entries that allow an access of
/// some value are used.
#[test]
fn an_object_of_unknown_class_is_of_the_values_that_have_the_name() {
    let p = Project::new("names_unique_values");
    p.write("org/__init__.py", "");
    for (domain, class) in [
        ("d00", "value"),
        ("d01", "value"),
        ("d02", "value"),
        ("d02", "sum"),
    ] {
        p.write(&format!("org/{domain}/__init__.py"), "").write(
            &format!("org/{domain}/model.py"),
            &format!("class State:\n    def __init__(self) -> None:\n        self.value = 0\n        self.{class} = 0\n"),
        );
    }
    p.write(
        "org/d01/store.py",
        "def own(state) -> None:\n    state.value = 1\n",
    )
    .write(
        "org/d00/other.py",
        "def cross(state) -> None:\n    state.sum = 1\n    state.value = 1\n",
    )
    .write(
        "heki.toml",
        &format!("{DOMAIN_STATE}message = \"ask {{domain}}\"\nunused-allowances = \"warning\"\n")
            .replace(
                "[\"org.{domain}.store.*\"]",
                "[\"org.{domain}.gone\", \"org.{domain}.store.*\"]",
            ),
    );
    assert_eq!(
        told(&p),
        [
            "org/d00/other.py:2 [domain-state] `cross` writes `sum` (by attribute) on an object of unknown class outside the write owners of `domain-state[d02]`: heki cannot tell whether it writes `org.d02.model.State.*`",
            "org/d00/other.py:3 [domain-state] `cross` writes `value` (by attribute) on an object of unknown class outside the write owners of `domain-state`: heki cannot tell whether it writes `org.d00.model.State.*`, `org.d01.model.State.*`, or 1 more",
        ]
    );
    let help: Vec<Value> = (diagnostics(&p, &[]).into_iter())
        .map(|d| d["help"].clone())
        .collect();
    assert_eq!(help, ["ask d02", "ask {domain}"]);
    let (_, _, err) = p.check(&[]);
    let unused: Vec<&str> = err
        .lines()
        .filter(|l| l.contains("allowed no access"))
        .collect();
    assert_eq!(unused.len(), 1, "{err}");
    assert!(unused[0].contains("`org.{domain}.gone`"), "{err}");
}

/// A target written with the name of an attribute matches the name for every value. An access is
/// of the values whose class has it: of one alone, the code of another value is outside, and of
/// several, a package without the class is none of those the report lists.
#[test]
fn a_written_out_attribute_is_of_the_values_whose_class_has_it() {
    let p = Project::new("names_unique_written_out");
    let class = |more: &str| {
        format!("class State:\n    def __init__(self) -> None:\n        self.value = 0\n{more}")
    };
    let more = "        self.total = 0\n        self.cache = 1\n\n    def close(self) -> None:\n        pass\n";
    p.write("org/__init__.py", "")
        .write("org/shared.py", "def reset(o) -> None:\n    o.value = 0\n")
        .write("org/d00/model.py", &class(""))
        .write("org/d01/model.py", &class(more))
        .write(
            "org/d00/store.py",
            "def cross(o) -> None:\n    o.total = 1\n    print(o.cache)\n    o.close()\n    o.value = 1\n",
        );
    let table = |kind: &str, targets: &str, who: &str| {
        format!(
            "[[{kind}]]\nname = \"{who}\"\ntargets = [{targets}]\nallowed-{who} = [\"org.{{domain}}.store.*\"]\n"
        )
    };
    let state = "org.{domain}.model.State";
    p.write(
        "heki.toml",
        &[
            table(
                "write-owners",
                &format!("\"{state}.total\", \"{state}.value\""),
                "writers",
            ),
            table("read-owners", &format!("\"{state}.cache\""), "readers"),
            table("call-owners", &format!("\"{state}.close\""), "callers"),
        ]
        .concat(),
    );
    assert_eq!(
        told(&p),
        [
            "org/d00/store.py:2 [writers] `cross` writes `total` (by attribute) on an object of unknown class outside the write owners of `writers[d01]`: heki cannot tell whether it writes `org.d01.model.State.total`",
            "org/d00/store.py:3 [readers] `cross` reads `cache` (by attribute) on an object of unknown class outside the read owners of `readers[d01]`: heki cannot tell whether it reads `org.d01.model.State.cache`",
            "org/d00/store.py:4 [callers] `cross` calls `close` on an object of unknown class outside the call owners of `callers[d01]`: heki cannot tell whether it calls `org.d01.model.State.close`",
            "org/shared.py:2 [writers] `reset` writes `value` (by attribute) on an object of unknown class outside the write owners of `writers`: heki cannot tell whether it writes `org.d00.model.State.value` or `org.d01.model.State.value`",
        ]
    );
}

/// A run over part of the project has the values of the files it reads.
#[test]
fn a_run_over_a_part_has_the_domains_of_its_files() {
    let p = two_domains("names_part");
    let hand = ["d00", "d01"].map(|domain| {
        (DOMAIN_STATE.replace("{domain}", domain))
            .replace("domain-state", &format!("domain-state[{domain}]"))
    });
    for part in [
        &["org/d00"][..],
        &["org/d00/store.py"],
        &["org/d00", "org/d01/model.py"],
    ] {
        p.write("heki.toml", &hand.concat());
        let expected = comparable(diagnostics(&p, part));
        p.write("heki.toml", DOMAIN_STATE);
        assert_eq!(comparable(diagnostics(&p, part)), expected, "{part:?}");
    }
}

/// A run over part of the project fails for no entry whose name has no value there, as for the
/// contracts written by hand. A run over the project fails for the entry that names nothing yet,
/// and for no other of its table.
#[test]
fn an_entry_without_a_value_fails_a_run_over_the_project_alone() {
    let p = Project::new("names_no_value_yet");
    p.write("org/__init__.py", "").write("tools/run.py", "");
    domain(&p, "d00", "d00");
    domain(&p, "d01", "d01");
    let later = DOMAIN_STATE.replace(
        "targets = [",
        "targets = [\"later.{domain}.model.State.*\", ",
    );
    let by_hand = |table: &str| {
        let of = |domain: &str| {
            (table.replace("{domain}", domain))
                .replace("domain-state", &format!("domain-state-{domain}"))
        };
        [of("d00"), of("d01")].concat()
    };
    for table in [DOMAIN_STATE, &later] {
        for text in [table, &by_hand(table)] {
            p.write("heki.toml", text);
            for part in [&["tools"][..], &["org/d00"], &["org/d00/store.py", "tools"]] {
                let (code, out, err) = p.check(part);
                assert_eq!((code, out.as_str()), (0, ""), "{part:?}\n{text}\n{err}");
                assert!(!err.contains(" entry `"), "{part:?}\n{text}\n{err}");
            }
        }
    }
    p.write("heki.toml", DOMAIN_STATE);
    assert_eq!((told(&p), warnings(&p)), (Vec::new(), Vec::new()));
    for (text, entries) in [
        (&later, &["later.{domain}"][..]),
        (&by_hand(&later), &["later.d00", "later.d01"]),
    ] {
        p.write("heki.toml", text);
        // Each is an error, and no other entry is told.
        let (found, lines) = (told(&p), warnings(&p));
        assert_eq!([found.len(), lines.len()], [entries.len(); 2], "{lines:?}");
        for (entry, told) in entries.iter().zip(&found) {
            let named = format!("`targets` entry `{entry}.model.State.*`");
            assert!(told.contains(&named), "{found:?}");
        }
    }
}

/// The packages `names` of `org`, each with the modules `modules`: a path below it and its text,
/// where `{d}` stands for the package.
fn packages(p: &Project, names: &[&str], modules: &[(&str, &str)]) {
    p.write("org/__init__.py", "");
    for name in names {
        p.write(&format!("org/{name}/__init__.py"), "");
        for (path, text) in modules {
            p.write(&format!("org/{name}/{path}"), &text.replace("{d}", name));
        }
    }
}

const STATE: &str = "class State:\n    def __init__(self) -> None:\n        self.total = 0\n";
const OWN: &str =
    "from org.{d}.model import State\n\n\ndef own(state: State) -> None:\n    state.total = 1\n";

/// An entry that names nothing for any value is told, though each value has a reason of its own.
#[test]
fn an_entry_is_unmatched_for_another_reason_in_each_value() {
    let p = Project::new("names_reasons");
    packages(&p, &["orders"], &[("model.py", STATE)]);
    packages(&p, &["billing"], &[("api.py", "")]);
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.typo\"]\n",
    );
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 1, "{err}");
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    let told = "`targets` entry `org.{domain}.model.State.typo` of write-owners `state` (from heki.toml:3; contract at heki.toml:1) names nothing for any value of `{domain}` (for `billing`: ";
    assert!(found[0].contains(told), "{found:?}");
    // The parts of a selector table are told apart: each of the two names something for a value.
    let table = |exclude: &str| {
        format!(
            "[[write-owners]]\nname = \"state\"\ntargets = [{{ classes = {{ modules = [\"org.{{domain}}.*\"] }}, attributes = \"*\", exclude = [{exclude}] }}]\n"
        )
    };
    packages(
        &p,
        &["billing"],
        &[("model.py", "class Rate:\n    value = 0\n    more = 0\n")],
    );
    packages(
        &p,
        &["orders"],
        &[("rate.py", "class Rate:\n    other = 0\n")],
    );
    let each = "\"org.{domain}.model.State.total\", \"org.{domain}.model.Rate.value\"";
    p.write("heki.toml", &table(each));
    assert_eq!(warnings(&p), [""; 0]);
    p.write(
        "heki.toml",
        &table(&format!("{each}, \"org.{{domain}}.model.Rate.gone\"")),
    );
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("has a part that names nothing for any value of `{domain}` (for `"),
        "{found:?}"
    );
}

/// A part of a selector table is one of the table for every value: it is unused when no value uses
/// it and one could, and the reason is of that part. A value for which the table selects nothing
/// before its `exclude` entries says nothing of them.
#[test]
fn a_part_of_a_table_is_judged_over_every_value() {
    let class = |name: &str, members: &[&str]| {
        let members = members.iter().map(|m| format!("    {m} = 0\n"));
        format!("class {name}:\n{}\n\n", String::from_iter(members))
    };
    let all = "classes = \"org.{d}.model.S\", attributes = \"*\"";
    let nested = "classes = { modules = [\"org.{d}.model\"], exclude = [\"org.{d}.model.Ignore\"] }, attributes = \"*\"";
    let cases = [
        // Each alternative names a member in one package, and nothing is left in either.
        (
            [class("S", &["x"]), class("S", &["y"])],
            "classes = \"org.{d}.model.S\", attributes = \"{x,y}\", exclude = [\"org.{d}.model.S.*\"]"
                .to_owned(),
            "names nothing for any value of `{d}` (for `a`: selects nothing after `exclude`)",
        ),
        // The entry takes all there is in one package.
        (
            [class("S", &["x"]), class("S", &["y"])],
            format!("{all}, exclude = [\"org.{{d}}.model.S.x\"]"),
            "",
        ),
        // The entry of the table and that of its `classes` table are each used in one package.
        (
            [
                class("S", &["x", "y"]),
                class("Ignore", &["z"]) + &class("S", &["y"]),
            ],
            format!("{nested}, exclude = [\"org.{{d}}.model.S.x\"]"),
            "",
        ),
        // No package uses the last entry.
        (
            [class("S", &["x", "k"]), class("S", &["y", "k"])],
            format!(
                "{all}, exclude = [\"org.{{d}}.model.S.y\", \"org.{{d}}.model.S.x\", \"org.{{d}}.model.S.z\"]"
            ),
            "has a part that names nothing for any value of `{d}` (for `a`: has an `exclude` entry, `org.a.model.S.z`, that excludes nothing of this table's selection)",
        ),
        // One package has no class to exclude anything of.
        (
            [class("S", &["x", "k"]), class("Other", &["x"])],
            format!("{all}, exclude = [\"org.{{d}}.model.S.x\"]"),
            "",
        ),
    ];
    for (i, (models, table, told)) in cases.iter().enumerate() {
        let p = Project::new(&format!("names_parts_{i}"));
        for (name, model) in ["a", "b"].iter().zip(models) {
            packages(&p, &[name], &[("model.py", model)]);
        }
        p.write(
            "heki.toml",
            &format!("[[write-owners]]\nname = \"w\"\ntargets = [{{ {table} }}]\n"),
        );
        let (code, _, err) = p.check(&[]);
        assert_eq!(code, i32::from(!told.is_empty()), "{table}\n{err}");
        let found = warnings(&p);
        assert_eq!(found.len(), usize::from(!told.is_empty()), "{found:?}");
        assert!(found.iter().all(|w| w.contains(told)), "{found:?}");
    }
}

/// The reason keeps that the code may give a class any attribute.
#[test]
fn an_attribute_the_code_may_name_at_run_time_is_told_as_such() {
    let p = Project::new("names_run_time");
    let fill = "\n\ndef fill(state: State, name: str) -> None:\n    setattr(state, name, 1)\n";
    packages(&p, &["a", "b"], &[("model.py", &format!("{STATE}{fill}"))]);
    p.write(
        "heki.toml",
        "[lint]\nunmatched-contract-entries = \"error\"\n\n[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.typo\"]\nallowed-writers = [\"*\"]\n",
    );
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    let reason =
        "`org.a.model.State` in the analyzed files, unless it is one the code names at run time)";
    assert!(found[0].ends_with(reason), "{found:?}");
}

/// Only a package or a module an import can name is a value: a directory or a file may be named
/// by other text.
#[test]
fn a_value_is_a_name_an_import_can_write() {
    let p = Project::new("names_importable");
    packages(&p, &["bad/a", "good"], &[("model.py", STATE)]);
    // Windows takes no `>` in the name of a file.
    #[cfg(unix)]
    p.write("org/a->b.py", "");
    p.write("org/bad..py", "x = 1\n")
        .write("org/two words.py", "")
        .write(
            "heki.toml",
            "[[write-owners]]\nname = \"state\"\ntargets = [\"org.bad.{domain}.model.State.typo\"]\n",
        );
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("(for `a`: names no "), "{found:?}");
    p.write(
        "heki.toml",
        "[[import-boundaries]]\nname = \"no-os\"\nimporters = [\"org.{part}.*\"]\nexclude = [\"org.{part}\"]\nforbid-imports = [\"os\"]\n",
    );
    assert_eq!(diagnostics(&p, &[]).len(), 0);
    // A sign that joins two letters is no letter itself.
    let joined = "\u{915}\u{94d}\u{937}";
    packages(&p, &[joined], &[("api.py", "import os\n")]);
    let found = told(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains(&format!("`no-os[{joined}]`")),
        "{found:?}"
    );
}

/// A table whose names have no value is no contract: its text is no glob that code may match. Its
/// entries are told, as an error where they say what it guards, and it stays a row of the summary.
#[test]
fn a_table_without_values_is_no_contract() {
    let p = Project::new("names_without_values");
    p.write(
        "org.py",
        "import time\n\n\nclass domain:\n    def run(self) -> None:\n        time.sleep(1)\n",
    )
    .write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"quiet\"\nscopes = [\"org.{domain}.run\"]\nforbid = [\"sleep\"]\nallow-calls = [\"org.{domain}.run\", \"org.gone\"]\n",
    );
    let (errors, found) = (told(&p), warnings(&p));
    let why = "holds `{domain}`, which has no value in the analyzed files";
    assert_eq!((errors.len(), found.len()), (1, 2), "{errors:?}{found:?}");
    assert!(errors[0].contains("`scopes` entry"), "{errors:?}");
    for (key, told) in ["scopes", "allow-calls"].iter().zip(&found) {
        assert!(
            told.contains(&format!("`{key}` entry `org.{{domain}}.run`")),
            "{found:?}"
        );
        assert!(told.contains(why), "{found:?}");
    }
    let report = summary(&p);
    let [quiet] = &report["contracts"].as_array().unwrap()[..] else {
        panic!("{report:#}");
    };
    let entries = quiet["entries"].as_array().unwrap();
    assert_eq!(entries[0]["entry"], "org.{domain}.run", "{quiet:#}");
    assert_eq!(entries[0]["matches"], false, "{quiet:#}");
    assert_eq!(quiet["names"], serde_json::json!(["domain"]), "{quiet:#}");
    assert_eq!(quiet["instances"], serde_json::json!([]), "{quiet:#}");
    let (_, out, _) = p.heki(&["inspect", "--contracts"]);
    let line =
        "\neffect-boundaries `quiet`, for each `domain` (0): no value in the analyzed files\n";
    assert!(out.contains(line), "{out}");
    // Every module is in none of the layers or entries, and the table judges none.
    for key in ["layers", "independent"] {
        p.write(
            "heki.toml",
            &format!("[[import-boundaries]]\nname = \"stack\"\n{key} = [\"org.{{domain}}.api\", \"org.{{domain}}.db\"]\n"),
        );
        let stack = &summary(&p)["contracts"][0];
        assert_eq!(stack["in_no_layer"]["modules"], 1, "{stack:#}");
        assert_eq!(stack["in_no_layer"]["examples"][0], "org", "{stack:#}");
        assert_eq!(stack[key][0]["modules"], 0, "{stack:#}");
        assert_eq!(stack["matched_definitions"], 0, "{stack:#}");
        assert_eq!(stack["checked_sites"], 0, "{stack:#}");
    }
}

/// An entry of a table that is no contract is not judged, and takes nothing from the same entry
/// of a table that is one, whichever comes first.
#[test]
fn an_entry_is_told_of_the_tables_that_are_contracts() {
    let p = Project::new("names_shared_entry");
    p.write("app.py", "class State:\n    value = 0\n");
    let table = |name: &str, targets: &str| {
        format!(
            "[[write-owners]]\nname = \"{name}\"\ntargets = [\"{targets}\"]\nallowed-writers = [\"app.typo\"]\n"
        )
    };
    let tables = [
        table("none", "gone.{domain}.State.value"),
        table("one", "app.State.value"),
    ];
    for order in [[0, 1], [1, 0]] {
        p.write("heki.toml", &order.map(|i| tables[i].as_str()).concat());
        let found = warnings(&p);
        let typo: Vec<&String> = found.iter().filter(|w| w.contains("`app.typo`")).collect();
        assert_eq!(typo.len(), 1, "{found:?}");
        assert!(
            typo[0].contains(" of write-owners `one` (from"),
            "{found:?}"
        );
    }
}

fn summary(p: &Project) -> Value {
    let (code, out, err) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    assert_eq!(code, 0, "{out}\n{err}");
    serde_json::from_str(&out).unwrap()
}

/// `guarded-by` is an entry like the others: one value with the lock is enough.
#[test]
fn a_lock_names_something_when_it_does_for_a_value() {
    let p = Project::new("names_lock");
    packages(&p, &["billing"], &[("model.py", STATE)]);
    let locked = format!("import threading\n\n\n{STATE}        self.lock = threading.Lock()\n");
    packages(&p, &["orders"], &[("model.py", &locked)]);
    let table = |lock: &str| {
        format!(
            "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{{domain}}.model.State.total\"]\nallowed-writers = [\"*\"]\nguarded-by = \"org.{{domain}}.model.State.{lock}\"\n"
        )
    };
    p.write("heki.toml", &table("lock"));
    assert_eq!(warnings(&p), [""; 0]);
    p.write("heki.toml", &table("gone"));
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("`guarded-by` entry `org.{domain}.model.State.gone` of write-owners `state` (contract at heki.toml:1) names nothing for any value of `{domain}`"),
        "{found:?}"
    );
}

/// The lock of a value guards the state of that value alone. A write on an object of unknown class
/// may be of any value, so it is one report of the whole table.
#[test]
fn a_lock_takes_the_value_of_its_contract() {
    let p = Project::new("names_lock_values");
    let locked = format!("import threading\n\n\n{STATE}        self.lock = threading.Lock()\n");
    let uses = "\
from org.billing.model import State
from org.orders.model import State as Other


def both(state: State, other: Other) -> None:
    with state.lock:
        state.total = 1
        other.total = 1


def loose(thing) -> None:
    with thing.lock:
        thing.total = 1
";
    packages(&p, &["billing", "orders"], &[("model.py", &locked)]);
    p.write("org/uses.py", uses).write(
        "heki.toml",
        "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.total\"]\nguarded-by = \"org.{domain}.model.State.lock\"\nfail = false\n",
    );
    let found = told(&p);
    let expected = [
        "org/uses.py:8 [state] `both` writes `org.orders.model.State.total` (by attribute) holding no `org.orders.model.State.lock`, the lock of `state[orders]`",
        "org/uses.py:13 [state] `loose` writes `total` (by attribute) on an object of unknown class outside the write owners of `state`: heki cannot tell whether it writes `org.billing.model.State.total` or `org.orders.model.State.total`",
    ];
    assert_eq!(found, expected);
    assert!((diagnostics(&p, &[]).iter()).all(|d| d["severity"] == "warning"));
    let counts = &summary(&p)["contracts"][0];
    let numbers = ["checked_sites", "unresolved_sites", "violations"].map(|key| &counts[key]);
    assert_eq!(numbers, [2, 1, 1]);
}

/// A package named as another segment of the entry: the text of the entry stays its writer's.
#[test]
fn a_value_that_is_also_a_literal_segment_is_told_as_written() {
    let p = Project::new("names_literal");
    packages(
        &p,
        &["store", "a"],
        &[("model.py", STATE), ("store.py", OWN)],
    );
    p.write(
        "heki.toml",
        "[lint]\nunmatched-contract-entries = \"error\"\n\n[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.total\"]\nallowed-writers = [\"org.{domain}.store.{own,gone}\"]\n",
    );
    let found = warnings(&p);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("lists `org.{domain}.store.gone`, which names nothing for any value"),
        "{found:?}"
    );
}

/// An allowance is covered when another one covers it for every value.
#[test]
fn an_allowance_is_covered_for_every_value_or_not() {
    let p = Project::new("names_covered");
    packages(
        &p,
        &["orders", "billing"],
        &[("model.py", STATE), ("store.py", OWN)],
    );
    let cross = "\n\ndef cross(state: Other) -> None:\n    state.total = 2\n";
    let own = OWN.replace("{d}", "billing");
    p.write(
        "org/billing/store.py",
        &format!("from org.orders.model import State as Other\n{own}{cross}"),
    )
    .write(
        "heki.toml",
        "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.total\"]\nallowed-writers = [\"org.{domain}.store.*\", \"org.billing.store.cross\", \"org.{domain}.store.own\"]\n",
    );
    let report = summary(&p);
    let entries = report["contracts"][0]["entries"].as_array().unwrap();
    let covered: Vec<&Value> = entries.iter().map(|e| &e["covered_by"]).collect();
    assert_eq!(covered[0], &Value::Null, "{report:#}");
    assert_eq!(covered[1], &Value::Null, "{report:#}");
    assert_eq!(covered[2], "org.{domain}.store.*", "{report:#}");
}

/// The summary counts what is written: a table once for the defaults it takes, and a module once
/// for a layer, however many values name it.
#[test]
fn the_summary_counts_tables_and_layers_as_written() {
    let p = Project::new("names_counts");
    packages(&p, &["a", "b", "c"], &[("model.py", STATE)]);
    packages(&p, &["other"], &[("foo.py", "")]);
    packages(&p, &["solo"], &[("api.py", "")]);
    p.write(
        "heki.toml",
        "[write-owners-defaults]\nunused-allowances = \"warning\"\n\n[[write-owners]]\nname = \"named\"\ntargets = [\"org.{d}.model.State.total\"]\nunused-allowances = \"ignore\"\n\n[[write-owners]]\nname = \"one\"\ntargets = [\"org.a.model.State.total\"]\nunused-allowances = \"error\"\n\n[[import-boundaries]]\nname = \"stack\"\nlayers = [{ modules = [\"org.{d}.foo\", \"org.other.{d}\"] }, \"org.{d}.api\"]\n",
    );
    let report = summary(&p);
    let defaults = &report["defaults"][0];
    assert_eq!(defaults["tables"], 2, "{defaults:#}");
    let stack = &report["contracts"][2];
    let modules: Vec<&Value> = (stack["layers"].as_array().unwrap().iter())
        .map(|layer| &layer["modules"])
        .collect();
    assert_eq!(modules, [1, 1], "{stack:#}");
}

/// The proposals of a project whose defaults hold a name are tables the configuration reads:
/// one that would inherit the name without holding it is left out.
#[test]
fn a_proposal_that_would_inherit_a_name_is_left_out() {
    let p = Project::new("names_recommend");
    packages(&p, &["a"], &[("model.py", STATE), ("store.py", OWN)]);
    let read = "from pkg.models import Box\n\n\ndef read(b: Box):\n    return b.fixed, b.items\n";
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/models.py",
            "class Box:\n    def __init__(self):\n        self.fixed = 1\n        self.items = []\n\n\ndef push(b: Box, x):\n    b.items.append(x)\n",
        )
        .write("pkg/r1.py", read)
        .write("pkg/r2.py", read);
    let config = |default: &str| {
        format!(
            "[write-owners-defaults]\nallowed-writers = [\"{default}\"]\n\n[[write-owners]]\nname = \"state\"\ntargets = [\"org.{{domain}}.model.State.total\"]\n"
        )
    };
    let mut proposed = Vec::new();
    for default in ["org.a.store.*", "org.{domain}.store.*"] {
        p.write("heki.toml", &config(default));
        let (code, out, err) = p.heki(&["recommend", "--output-format", "json"]);
        assert_eq!(code, 0, "{out}\n{err}");
        let report: Value = serde_json::from_str(&out).unwrap();
        let toml = report["config_toml"].as_str().unwrap();
        p.write("heki.toml", &format!("{}\n{toml}", config(default)));
        let (code, out, err) = p.check(&[]);
        assert!(code < 2, "{toml}\n{out}\n{err}");
        proposed.push(toml.to_owned());
    }
    assert!(proposed[0].contains("pkg.models.Box.fixed"), "{proposed:?}");
    assert!(
        !proposed[1].contains("pkg.models.Box.fixed"),
        "{proposed:?}"
    );
    assert!(proposed[1].contains("pkg.models.Box.*"), "{proposed:?}");
}
