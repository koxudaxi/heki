//! The `layers` of an `import-boundaries` contract end to end (`IMP201`): a module of a layer
//! imports its own layer and the lower ones, not a higher one, by a statement or, with `reach`,
//! through modules in no layer. And its `independent`: a module of an entry imports none of
//! another entry.

mod common;

use common::Project;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let (code, out, err) = p.check(&[&["--output-format", "json"], args].concat());
    assert!(code == 0 || code == 1, "{code}: {out}\n{err}");
    common::of_rules(serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}")))
}

/// The reports of `heki check`, each as `path:line target`.
fn reports(p: &Project) -> BTreeSet<String> {
    let found = diagnostics(p, &[]);
    let of = |d: &Value| {
        assert_eq!(d["rule_code"], "IMP201", "{d}");
        let (path, target) = (d["path"].as_str().unwrap(), d["target"].as_str().unwrap());
        format!("{path}:{} {target}", d["line"])
    };
    let places: BTreeSet<String> = found.iter().map(of).collect();
    assert_eq!(places.len(), found.len(), "a report twice: {found:#?}");
    places
}

/// A project of `files` with one contract `app-layers` whose keys are `keys`.
fn layered(name: &str, keys: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    contract(&p, keys);
    for (file, text) in files {
        p.write(file, text);
    }
    p
}

fn contract(p: &Project, keys: &str) {
    p.write(
        "heki.toml",
        &format!("[[import-boundaries]]\nname = \"app-layers\"\n{keys}\n"),
    );
}

/// `heki check` of a configuration that is an error: what it says.
fn error(p: &Project) -> String {
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 2, "{err}");
    err
}

/// Modules in four layers and in none, and the imports among them: `(from, to, in a function)`.
struct Graph {
    /// Each module with its layer, the top one being 0.
    modules: Vec<(String, Option<usize>)>,
    imports: Vec<(usize, usize, bool)>,
}

impl Graph {
    /// A graph of 4 layers of 3 modules and 6 modules in none, with `count` imports drawn from
    /// `seed`.
    fn drawn(seed: u64, count: usize) -> Self {
        let layered = (0..12).map(|i| (format!("app.l{}.m{}", i / 3, i % 3), Some(i / 3)));
        let free = (0..6).map(|i| (format!("app.free.f{i}"), None));
        let modules: Vec<_> = layered.chain(free).collect();
        let mut state = seed;
        let mut below = |n: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize % n
        };
        let mut imports = BTreeSet::new();
        while imports.len() < count {
            let (from, to) = (below(modules.len()), below(modules.len()));
            if from != to {
                imports.insert((from, to, below(3) == 0));
            }
        }
        // One import of a module in another: the first drawn.
        let mut seen = BTreeSet::new();
        let imports = (imports.into_iter()).filter(|&(from, to, _)| seen.insert((from, to)));
        Self {
            imports: imports.collect(),
            modules,
        }
    }

    fn write(&self, p: &Project, packages: bool) {
        for (m, (module, _)) in self.modules.iter().enumerate() {
            let mut text = "X = 1\n".to_owned();
            for &(_, to, in_function) in self.imports.iter().filter(|i| i.0 == m) {
                let to = &self.modules[to].0;
                text += &match in_function {
                    true => format!("def f_{}():\n    import {to}\n", to.replace('.', "_")),
                    false => format!("import {to}\n"),
                };
            }
            p.write(&format!("{}.py", module.replace('.', "/")), &text);
        }
        if packages {
            for package in ["app", "app/l0", "app/l1", "app/l2", "app/l3", "app/free"] {
                p.write(&format!("{package}/__init__.py"), "");
            }
        }
    }

    /// Each module with the modules of layers that its own `forbids` to which a chain of imports
    /// leads it through modules in no layer, with the imports in functions or without.
    fn chains(&self, functions: bool, forbids: Forbids) -> BTreeSet<(String, String)> {
        let mut out = BTreeSet::new();
        for (m, (module, layer)) in self.modules.iter().enumerate() {
            let Some(own) = layer else { continue };
            let mut seen = BTreeSet::from([m]);
            let mut queue = VecDeque::from([m]);
            while let Some(at) = queue.pop_front() {
                let steps = (self.imports.iter()).filter(|i| i.0 == at && (functions || !i.2));
                for &(_, to, _) in steps {
                    match self.modules[to].1 {
                        None if seen.insert(to) => queue.push_back(to),
                        Some(layer) if forbids(*own, layer) => {
                            out.insert((module.clone(), self.modules[to].0.clone()));
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }
}

/// Whether the modules of the first layer may not import those of the second.
type Forbids = fn(usize, usize) -> bool;

/// Over several graphs of modules, a table of layers gives the reports of the tables it stands
/// for, one for each layer below the top one. With `reach`, it gives each module of a higher layer
/// that a module of a layer is led to through modules in no layer, and nothing past a layer.
#[test]
fn layers_equal_written_out_boundaries() {
    list_equals_written_out_boundaries("layers", |own, other| other < own);
}

/// The same of a table of independent entries, which stands for one table for each entry.
#[test]
fn independent_equals_written_out_boundaries() {
    list_equals_written_out_boundaries("independent", |own, other| other != own);
}

fn list_equals_written_out_boundaries(key: &str, forbids: Forbids) {
    let list = format!(
        "{key} = [\"app.l0.*\", {{ modules = [\"app.l1.*\"] }}, \"app.{{l2,gone}}.*\", \"@low\"]"
    );
    let groups = "\n[groups]\nlow = [\"app.l3.m0\", \"app.l3.m[12]\"]";
    let unmatched = "\n[lint]\nunmatched-contract-entries = \"ignore\"";
    let mut written = String::new();
    for k in 0..4 {
        let forbidden: Vec<String> = (0..4)
            .filter(|&l| forbids(k, l))
            .map(|l| format!("\"app.l{l}.*\""))
            .collect();
        if forbidden.is_empty() {
            continue;
        }
        written += &format!(
            "\n[[import-boundaries]]\nname = \"of-{k}\"\nimporters = [\"app.l{k}.*\"]\nforbid-imports = [{}]\n",
            forbidden.join(", ")
        );
    }
    let mut all = 0;
    for seed in 0..8 {
        let graph = Graph::drawn(seed, 20 + 8 * seed as usize);
        let p = Project::new(&format!("{key}_written_out"));
        graph.write(&p, seed % 2 == 0);
        p.write("heki.toml", &written);
        let expected = reports(&p);
        contract(&p, &format!("{list}{groups}{unmatched}"));
        assert_eq!(reports(&p), expected, "seed {seed}");
        all += expected.len();

        // Without `__init__.py` files, as an import loads those of the packages above too.
        let p = Project::new(&format!("{key}_written_out_walks"));
        graph.write(&p, false);
        for (reach, functions) in [("all", true), ("import-time", false)] {
            contract(
                &p,
                &format!("{list}\nreach = \"{reach}\"{groups}{unmatched}"),
            );
            let found: BTreeSet<(String, String)> = (reports(&p).iter())
                .map(|report| {
                    let (place, target) = report.split_once(' ').unwrap();
                    let (path, _) = place.split_once(".py:").unwrap();
                    (path.replace('/', "."), target.to_owned())
                })
                .collect();
            let expected = graph.chains(functions, forbids);
            assert_eq!(found, expected, "seed {seed} {reach}");
            all += found.len();
        }
    }
    assert!(all > 200, "the graphs break too little: {all}");
}

const FOUR: &str = "layers = [\"app.api.*\", \"app.service.*\", { modules = [\"app.domain.*\", \"app.events.*\"] }, \"app.infra.*\"]";

/// One module for each of the layers of [`FOUR`], each importing the next one's, and a lower one.
const ORDERED: [(&str, &str); 5] = [
    (
        "app/api/views.py",
        "import app.api.forms\nimport app.service.pay\nimport app.infra.db\n",
    ),
    ("app/api/forms.py", "import app.domain.order\n"),
    (
        "app/service/pay.py",
        "import app.domain.order\nimport app.events.bus\n",
    ),
    (
        "app/domain/order.py",
        "import app.events.bus\nimport app.infra.db\n",
    ),
    ("app/events/bus.py", "import app.domain.order\n"),
];

/// Each module of a layer imports one of each layer above it, and each import is a report naming
/// the two layers.
#[test]
fn a_lower_layer_may_not_import_a_higher_one() {
    let p = layered("layers_order", FOUR, &ORDERED);
    p.write("app/infra/db.py", "X = 1\n");
    let layers = [
        ("app.api.views", "app.api.*"),
        ("app.service.pay", "app.service.*"),
        ("app.events.bus", "app.events.*"),
        ("app.infra.db", "app.infra.*"),
    ];
    for (low, (importer, own)) in layers.iter().enumerate() {
        for (imported, above) in &layers[..low] {
            let file = format!("{}.py", importer.replace('.', "/"));
            let before = p.read(&file);
            p.write(
                &file,
                &format!("def f():\n    import {imported}\n\n\n{before}"),
            );
            let (code, out, err) = p.check(&["--output-format", "full"]);
            assert_eq!(code, 1, "{err}");
            let text = format!(
                "`f` imports `{imported}` when it runs, in the layer `{above}` above `{own}`, a forbidden import of `app-layers`"
            );
            assert!(out.contains(&text), "{text}\n{out}");
            let help = format!(
                "= help: `{importer}` is in the layer `{own}`: move what it needs there or below, or move this code up"
            );
            assert!(out.contains(&help), "{help}\n{out}");
            let found = diagnostics(&p, &[]);
            assert_eq!(found.len(), 1, "{found:#?}");
            // The entry named is the one that holds the module imported.
            let entry = match *above {
                "app.events.*" => "{ modules = [\"app.domain.*\", \"app.events.*\"] }",
                above => above,
            };
            assert_eq!(
                found[0]["contract_locations"][1]["message"],
                format!("`layers` entry `{entry}`")
            );
            p.write(&file, &before);
        }
    }
    // The contract's message replaces the help.
    contract(&p, &format!("{FOUR}\nmessage = \"see docs/layers.md\""));
    p.write("app/infra/db.py", "from app.api.views import show\n");
    let (_, out, _) = p.check(&["--output-format", "full"]);
    assert!(
        out.contains(
            "`<module>` imports `app.api.views.show` while `app.infra.db` loads, in the layer `app.api.*` above `app.infra.*`, a forbidden import of `app-layers`"
        ) && out.contains("= help: see docs/layers.md"),
        "{out}"
    );
}

/// A layer imports itself, its siblings in one table, every lower layer, and code in no layer.
#[test]
fn lower_and_own_layers_are_free() {
    let p = layered("layers_free", FOUR, &ORDERED);
    p.write("app/infra/db.py", "import json\nimport app\nimport tools\n")
        .write("app/__init__.py", "")
        .write("tools.py", "import app.api.views\n");
    let (code, out, err) = p.check(&[]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
}

/// `"@api"` is one layer, whatever number of modules the group lists, as the table of it is.
#[test]
fn a_group_is_one_layer() {
    for low in ["\"@low\"", "{ modules = [\"@low\"] }"] {
        let p = layered(
            "layers_group",
            &format!("layers = [\"app.top\", {low}]\n\n[groups]\nlow = [\"app.a\", \"app.b\"]"),
            &[
                ("app/top.py", ""),
                ("app/a.py", "import app.b\nimport app.top\n"),
                ("app/b.py", "import app.a\nimport app.top\n"),
            ],
        );
        assert_eq!(
            Vec::from_iter(reports(&p)),
            ["app/a.py:2 app.top", "app/b.py:2 app.top"]
        );
    }
    // Without a name, the contract is named by its first layer as written.
    let p = Project::new("layers_group_name");
    p.write(
        "heki.toml",
        "[groups]\nhigh = [\"app.top\"]\n\n[[import-boundaries]]\nlayers = [\"@high\", \"app.a\", \"app.b\"]\n",
    )
    .write("app/top.py", "")
    .write("app/b.py", "")
    .write("app/a.py", "import app.top\n");
    let (_, out, _) = p.check(&[]);
    assert!(out.contains("a forbidden import of `@high +2`"), "{out}");
}

const TWO: &str = "layers = [\"app.high.*\", \"app.low.*\"]";

/// A chain from a layer to a higher one through modules in no layer is one report, at the import
/// that starts it, with its steps.
#[test]
fn a_chain_through_code_without_a_layer_is_one_report() {
    for reach in ["all", "import-time"] {
        let p = layered(
            "layers_chain",
            &format!("{TWO}\nreach = \"{reach}\""),
            &[
                ("app/low/a.py", "import glue\n"),
                ("glue.py", "import more\n"),
                ("more.py", "import app.high.b\n"),
                ("app/high/b.py", "import glue\n"),
            ],
        );
        let found = diagnostics(&p, &[]);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0]["path"], "app/low/a.py");
        assert_eq!(
            found[0]["message"],
            "`<module>` imports `glue` while `app.low.a` loads, and `app.high.b` through it, in the layer `app.high.*` above `app.low.*`, a forbidden import of `app-layers`"
        );
        assert_eq!(found[0]["related"].as_array().unwrap().len(), 2);
    }
    let p = layered(
        "layers_chain_statement",
        TWO,
        &[
            ("app/low/a.py", "import glue\n"),
            ("glue.py", "import app.high.b\n"),
            ("app/high/b.py", ""),
        ],
    );
    assert!(reports(&p).is_empty());
}

/// What lies past a module of a layer is that module's own report: neither the modules of its
/// layer that import it nor those below it repeat it, and past the higher module nothing is
/// judged.
#[test]
fn a_chain_through_a_layer_is_reported_there_once() {
    let p = layered(
        "layers_chain_once",
        "layers = [\"app.high.*\", \"app.mid.*\", \"app.low.*\"]\nreach = \"all\"\nunresolved = \"report\"\n\n[lint]\nextend-select = [\"IMP202\"]",
        &[
            ("app/low/a.py", "import app.low.b\n"),
            ("app/low/b.py", "import glue\n"),
            ("glue.py", "import app.mid.c\n"),
            ("app/mid/c.py", "import app.mid.d\n"),
            ("app/mid/d.py", "import app.high.e\n"),
            // What the module cannot name is judged where a layer is led to it, not past it.
            (
                "app/high/e.py",
                "import app.high.f\nimport importlib\nimport sys\n\nimportlib.import_module(sys.argv[1])\n",
            ),
            ("app/high/f.py", ""),
        ],
    );
    assert_eq!(
        Vec::from_iter(reports(&p)),
        ["app/low/b.py:1 app.mid.c", "app/mid/d.py:1 app.high.e"]
    );
}

/// The exceptions of a contract hold for every layer, and each is marked as used by any of them.
#[test]
fn exceptions_of_layers() {
    let files = [
        ("app/high/types.py", ""),
        ("app/high/views.py", ""),
        (
            "app/mid/a.py",
            "import app.high.types\nimport app.high.views\n",
        ),
        ("app/low/b.py", "import app.high.types\nimport app.mid.a\n"),
        ("app/low/old.py", "import app.high.views\n"),
    ];
    let layers = "layers = [\"app.high.*\", \"app.mid.*\", \"app.low.*\"]";
    let p = layered("layers_exceptions", layers, &files);
    assert_eq!(reports(&p).len(), 5);
    let exceptions = "allow-imports = [\"app.high.types\"]\n\
         exclude = [\"app.low.old\", { importer = \"app.low.b\", imported = \"app.mid.a\" }]\n\
         unused-allowances = \"error\"";
    for reach in ["statement", "all", "import-time"] {
        contract(&p, &format!("{layers}\n{exceptions}\nreach = \"{reach}\""));
        assert_eq!(
            Vec::from_iter(reports(&p)),
            ["app/mid/a.py:2 app.high.views"],
            "{reach}"
        );
        let (_, _, err) = p.check(&[]);
        assert!(!err.contains("allowed no"), "{reach}: {err}");
    }
    // An exception for an import no layer forbids is unused, with a walk too.
    // Nor does a walk enter the package that holds its importer.
    for (reach, package) in [("statement", false), ("all", false), ("all", true)] {
        if package {
            p.write("app/__init__.py", "");
        }
        contract(
            &p,
            &format!(
                "{layers}\nreach = \"{reach}\"\nunused-allowances = \"error\"\n\
                 allow-imports = [\"app.high.types\", \"app.high.views\", \"app.mid.*\", \"app.low.b\"]\n\
                 exclude = [\"app.high.views\", {{ importer = \"app.low.old\", imported = \"app.low.b\" }}]"
            ),
        );
        p.write(
            "app/low/old.py",
            "import app.high.views\nimport app.low.b\n",
        );
        let (code, _, err) = p.check(&[]);
        assert_eq!(code, 1, "{err}");
        for unused in [
            "app.low.b",
            "app.high.views",
            "{ importer = \"app.low.old\", imported = \"app.low.b\" }",
        ] {
            assert!(
                err.contains(&format!("entry `{unused}`")),
                "{reach} {package} {unused}: {err}"
            );
        }
        assert_eq!(
            err.matches("allowed no").count(),
            3,
            "{reach} {package}: {err}"
        );
    }
}

/// `layers` with a key it replaces, or with fewer than two of them, is a configuration error, and
/// so is what no layer can be.
#[test]
fn layers_refuse_other_keys() {
    let p = layered(
        "layers_errors",
        TWO,
        &[("app/low/a.py", ""), ("app/high/b.py", "")],
    );
    for (key, value) in [
        ("importers", "[\"app.*\"]"),
        ("forbid-imports", "[\"app.high.*\"]"),
        ("entry-packages", "[\"app.high\"]"),
        ("relative-imports", "[\"app.high.*\"]"),
    ] {
        contract(&p, &format!("{TWO}\n{key} = {value}"));
        let err = error(&p);
        assert!(
            err.starts_with(&format!(
                "error: heki.toml:4:1: `{key}` beside `layers` in import-boundaries `app-layers`\n"
            )) && err.contains(&format!(
                "= help: `layers` says which modules the contract judges and what they may not import: remove `{key}`, or write it in a table of its own\n"
            )),
            "{err}"
        );
    }
    for (keys, what) in [
        ("layers = []", "heki.toml:3:1: no layer in `layers`"),
        (
            "layers = [\"app.*\"]",
            "heki.toml:3:1: only one layer in `layers`",
        ),
        (
            "layers = [\"<stdlib>\", \"app.*\"]",
            "group `<stdlib>` in import-boundaries.layers",
        ),
        (
            "layers = [\"app.high.*\", { modules = [] }]",
            "`modules` takes a non-empty list of strings",
        ),
        (
            "layers = [\"app.high.*\", {}]",
            "a table of modules takes `modules`",
        ),
        (
            "layers = [\"app.high.*\", { modules = [\"app\"], names = [\"x\"] }]",
            "unknown key `names` in a table of modules, which takes `modules`",
        ),
        (
            "layers = [\"app.high.*\", 3]",
            "a module pattern, or a table with `modules`",
        ),
        ("layers = [\"@gone\", \"app.high.*\"]", "gone"),
        (
            "layers = [\"@tables\", \"app.high.*\"]\n[groups]\ntables = [{ modules = [\"app\"] }]",
            "tables",
        ),
    ] {
        contract(&p, keys);
        let err = error(&p);
        assert!(err.contains(what), "{keys}: {err}");
    }
    // Layers are of one contract, so the defaults table takes none.
    p.write(
        "heki.toml",
        &format!("[import-boundaries-defaults]\n{TWO}\n\n[[import-boundaries]]\nname = \"a\"\n"),
    );
    let err = error(&p);
    assert!(err.contains("layers"), "{err}");
}

/// A module in two layers is an error of the entry that names it again. Until it is fixed the
/// module is judged as in both.
#[test]
fn a_module_in_two_layers_is_an_error() {
    let p = layered(
        "layers_two",
        "layers = [\"app.api.*\", \"app.service.*\", \"app.*\"]",
        &[
            ("app/__init__.py", ""),
            ("app/api/views.py", "import app.other\n"),
            // A second module in the same two layers, which are named once with the first.
            ("app/api/zones.py", ""),
            ("app/service/pay.py", "import app.api.views\n"),
            ("app/other.py", "import app.api.views\n"),
        ],
    );
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 1);
    let of = "error: `layers` entry `app.*` of import-boundaries `app-layers` (from heki.toml:3; contract at heki.toml:1) names";
    assert!(
        err.contains(&format!("{of} `app.api.views`, which the layer `app.api.*` holds already: a module has one layer\n"))
            && err.contains(&format!("{of} `app.service.pay`, which the layer `app.service.*` holds already: a module has one layer\n")),
        "{err}"
    );
    assert_eq!(err.matches("holds already").count(), 2, "{err}");
    assert_eq!(
        Vec::from_iter(reports(&p)),
        [
            "app/other.py:1 app.api.views",
            "app/service/pay.py:1 app.api.views"
        ]
    );
    // With a walk too, each of its imports is judged.
    contract(
        &p,
        "layers = [\"app.api.*\", \"app.service.*\", \"app.*\"]\nreach = \"all\"\n\n[lint]\nunmatched-contract-entries = \"ignore\"",
    );
    let found = reports(&p);
    assert!(
        found.contains("app/other.py:1 app.api.views")
            && found.contains("app/service/pay.py:1 app.api.views"),
        "{found:?}"
    );
}

/// A package without a file is no module, so two layers whose patterns share only its name hold no
/// module together, and a layer or an importer that names nothing else names no module.
#[test]
fn a_package_without_a_file_is_in_no_layer() {
    let keys = "layers = [\"*.api\", \"app.feature.*\"]";
    let files = [("app/feature/api/views.py", ""), ("web/api.py", "")];
    let p = layered("layers_namespace", keys, &files);
    let (code, out, err) = p.check(&[]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert!(!err.contains("`layers` entry"), "{err}");
    for (keys, entry) in [
        ("layers = [\"app.*.api\", \"web.*\"]", "app.*.api"),
        (
            "importers = [\"app.feat?re\"]\nforbid-imports = [\"web\"]",
            "app.feat?re",
        ),
    ] {
        contract(&p, keys);
        let (code, _, err) = p.check(&[]);
        assert_eq!(code, 1, "{keys}: {err}");
        let key = keys.split_once(' ').unwrap().0;
        assert!(
            err.contains(&format!("error: `{key}` entry `{entry}` ")),
            "{err}"
        );
        assert!(
            err.contains(" names no module in the analyzed files"),
            "{err}"
        );
    }
    // An import can name it.
    contract(
        &p,
        "importers = [\"web.*\"]\nforbid-imports = [\"app.feat?re\"]",
    );
    assert_eq!(p.check(&[]).0, 0);
}

/// The entries of `layers` are judged like those of `importers`, in a table too.
#[test]
fn a_layer_that_names_nothing_is_an_error() {
    let p = layered(
        "layers_nothing",
        "layers = [\"app.hihg.*\", { modules = [\"app.low\", \"ap.gone.*\"] }, { modules = [\"ap.none\"] }]",
        &[
            ("app/high/a.py", ""),
            ("app/low/__init__.py", "X = 1\n"),
            ("app/low/b.py", ""),
            ("app/low/c.py", ""),
        ],
    );
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 1);
    let places = "of import-boundaries `app-layers` (from heki.toml:3; contract at heki.toml:1)";
    let table = "`{ modules = [\"app.low\", \"ap.gone.*\"] }`";
    for line in [
        format!(
            "error: `layers` entry `app.hihg.*` {places} names no module in the analyzed files; `app.high.*` exists\n"
        ),
        format!(
            "error: `layers` entry {table} {places} lists `ap.gone.*`, which names no module in the analyzed files\n"
        ),
        format!(
            "error: `layers` entry `{{ modules = [\"ap.none\"] }}` {places} lists `ap.none`, which names no module in the analyzed files\n"
        ),
        format!(
            "warning: `layers` entry {table} {places} names only `app/low/__init__.py`, not the 2 modules below it: write `app.low.*` for all of them, or `app.low.__init__` if only the package is meant\n"
        ),
    ] {
        assert!(err.contains(&line), "{line}\n{err}");
    }
    // A form heki no longer reads is found inside the table and the group of a layer.
    for (low, line) in [("{ modules = [\"app.low{,.*}\"] }", 3), ("\"@low\"", 6)] {
        contract(
            &p,
            &format!("layers = [\"app.high.*\", {low}]\n\n[groups]\nlow = [\"app.low{{,.*}}\"]"),
        );
        let err = error(&p);
        assert!(
            err.contains("`app.low{,.*}` -> `app.low.*`")
                && err.contains(&format!("heki.toml:{line}")),
            "{err}"
        );
    }
}

/// A baseline keys a report by its import, not by the layers: a new layer moves no entry.
#[test]
fn inserting_a_layer_keeps_the_baseline() {
    let p = layered(
        "layers_baseline",
        TWO,
        &[
            ("app/low/a.py", "import app.high.b\n"),
            ("app/high/b.py", ""),
            ("app/mid/c.py", ""),
        ],
    );
    let baseline = ["--baseline", "baseline.toml"];
    let (code, _, err) = p.check(&["--update-baseline", "--baseline", "baseline.toml"]);
    assert_eq!(code, 0, "{err}");
    assert!(p.read("baseline.toml").contains("app.high.b"));
    contract(
        &p,
        "layers = [\"app.high.*\", \"app.mid.*\", \"app.low.*\"]",
    );
    let (code, out, err) = p.check(&baseline);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    p.write("app/mid/c.py", "import app.high.b\n");
    assert_eq!(p.check(&baseline).0, 1);
}

/// `heki inspect --contracts` counts the modules of each layer and those in none.
#[test]
fn inspect_counts_the_modules_of_each_layer() {
    let p = layered(
        "layers_inspect",
        "layers = [\"app.high.*\", { modules = [\"app.low.a\", \"app.low.b\"] }]",
        &[
            ("app/low/a.py", ""),
            ("app/low/b.py", ""),
            ("app/high/b.py", ""),
            ("main.py", ""),
            ("t1.py", ""),
            ("t2.py", ""),
        ],
    );
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!(code, 0, "{err}");
    let head = "\nLayers of import-boundaries `app-layers`, the top one first:\n  `app.high.*`: 1 module(s)\n  `{ modules = [\"app.low.a\", \"app.low.b\"] }`: 2 module(s)\n";
    let none = "  in no layer, not judged: 3 module(s) (`main`, `t1`, `t2`)\n";
    assert!(out.contains(&format!("{head}{none}")), "{out}");
    let json = || {
        let (_, out, _) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
        serde_json::from_str::<Value>(&out).unwrap()["contracts"][0].clone()
    };
    let report = json();
    assert_eq!(report["layers"][1]["modules"], 2);
    assert_eq!(report["in_no_layer"]["modules"], 3);
    p.write("t3.py", "");
    let (_, out, _) = p.heki(&["inspect", "--contracts"]);
    assert!(
        out.contains("4 module(s) (`main`, `t1`, `t2`, ...)"),
        "{out}"
    );
    contract(&p, "layers = [\"app.*\", \"{main,t1,t2,t3}\"]");
    assert!(json().get("in_no_layer").is_none());
    let (_, out, _) = p.heki(&["inspect", "--contracts"]);
    assert!(
        out.contains("Layers of") && !out.contains("in no layer"),
        "{out}"
    );
    contract(&p, "forbid-imports = [\"app.*\"]");
    let report = json();
    assert!(report.get("layers").is_none(), "{report}");
}

/// Imports heki cannot name are asked of the layers above as a forbidden import is.
#[test]
fn an_import_that_may_enter_a_higher_layer() {
    let p = layered(
        "layers_open",
        &format!("{TWO}\nunresolved = \"report\"\n\n[lint]\nextend-select = [\"IMP202\"]"),
        &[
            ("app/high/b.py", ""),
            (
                "app/low/a.py",
                "import importlib\n\n\ndef load(name: str, which: bool):\n    importlib.import_module(\"app.high.\" + name)\n    importlib.import_module(\"app.low.\" + name)\n    importlib.import_module(\"app.high.b\" if which else name)\n",
            ),
        ],
    );
    let found: BTreeMap<u64, String> = (diagnostics(&p, &[]).iter())
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(Vec::from_iter(found.keys().copied()), [5, 7], "{found:#?}");
    assert!(
        found
            .values()
            .all(|m| m.contains("which may be a forbidden import of `app-layers`")),
        "{found:#?}"
    );
}

/// An import of which heki knows only how the name starts may enter a higher layer where the
/// project has a module of that layer with such a name, whatever its pattern could match.
#[test]
fn an_import_known_by_its_start_enters_a_layer_through_a_module() {
    let p = layered(
        "layers_open_heads",
        "layers = [\"*.api\", \"app.mid.*\", \"app.low.*\"]\nunresolved = \"report\"\n\n[lint]\nextend-select = [\"IMP202\"]",
        &[
            ("app/api.py", ""),
            ("app/mid/a.py", ""),
            ("app/none.py", ""),
            // A package without a file, which the pattern of the highest layer matches.
            ("ext/api/v1.py", ""),
        ],
    );
    let import = |head: &str| {
        format!(
            "import importlib\n\n\ndef load(name):\n    importlib.import_module(\"{head}\" + name)\n"
        )
    };
    for (file, head, open) in [
        ("app/low/b.py", "app.", true),
        ("app/low/b.py", "app.a", true),
        ("app/low/b.py", "app.mid.", true),
        ("app/low/b.py", "app.low.", false),
        ("app/low/b.py", "app.n", false),
        ("app/low/b.py", "app.api.", false),
        ("app/low/b.py", "ext.", false),
        ("app/low/b.py", "other.", false),
        ("app/mid/b.py", "app.mid.", false),
        ("app/mid/b.py", "app.a", true),
    ] {
        p.write("app/low/b.py", "").write("app/mid/b.py", "");
        p.write(file, &import(head));
        let found = diagnostics(&p, &[]);
        assert_eq!(found.len(), usize::from(open), "{file} {head}: {found:#?}");
    }
}

/// An import of which heki knows only how the name starts enters no layer above when the contract
/// allows each module of one with such a name, and the entries that do are used.
#[test]
fn an_import_known_by_its_start_may_be_allowed() {
    for list in ["layers", "independent"] {
        let layers = format!("{list} = [\"*.api\", \"mid.*\", \"low\"]");
        let load =
            "import importlib\n\n\ndef load(name):\n    importlib.import_module(\"app.\" + name)\n";
        let p = layered(
            "layers_open_allowed",
            "",
            &[("app/api.py", ""), ("mid/a.py", ""), ("low.py", load)],
        );
        let run_as = |unresolved: &str, allowed: &str| {
            let keys = format!(
                "{layers}\nallow-imports = [{allowed}]\nunresolved = \"{unresolved}\"\nunused-allowances = \"error\"\n\n\
             [lint]\nextend-select = [\"IMP202\"]"
            );
            contract(&p, &keys);
            let (_, out, err) = p.check(&[]);
            let unused: Vec<String> = (err.lines())
                .filter(|line| line.contains("allowed no"))
                .map(|line| line.split('`').nth(3).unwrap().to_owned())
                .collect();
            (out.matches("IMP202").count(), unused)
        };
        let run = |allowed: &str| run_as("report", allowed);
        for allowed in [
            "\"app.api.*\"",
            "\"app.api\"",
            "\"*.api\"",
            "\"app.*\"",
            "\"<project>\"",
        ] {
            assert_eq!(run(allowed), (0, vec![]), "{list} {allowed}");
        }
        assert_eq!(run("\"mid.*\""), (1, vec!["mid.*".to_owned()]));
        // An import the contract would not report needs no entry.
        assert_eq!(
            run_as("ignore", "\"app.api\""),
            (0, vec!["app.api".to_owned()])
        );
        // One module is left that no entry allows, and the entry still allows the other.
        p.write("app/web/api.py", "");
        assert_eq!(run("\"app.api\""), (1, vec![]));
        assert_eq!(run("\"app.api\", \"app.web.*\""), (0, vec![]));
    }
}

/// `from pkg import api` may take a name of the package or the submodule: it may enter the layer
/// of `pkg.api` when the project has that module, and a package without a file is none.
#[test]
fn a_name_that_is_no_module_is_in_no_layer() {
    let p = layered(
        "layers_no_submodule",
        "",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/api/views.py", ""),
            ("other/api.py", ""),
            ("low.py", "from pkg import api\n"),
        ],
    );
    let found = |p: &Project, reach: &str| {
        contract(
            p,
            &format!(
                "layers = [\"*.api\", \"low\"]\nunresolved = \"report\"\nreach = \"{reach}\"\n\n\
                 [lint]\nextend-select = [\"IMP202\"]"
            ),
        );
        (diagnostics(p, &[]).iter())
            .map(|d| d["rule_code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    for reach in ["statement", "all"] {
        assert_eq!(found(&p, reach), Vec::<String>::new(), "{reach}");
    }
    // The package binds the name too, so the import may take either.
    p.write("pkg/__init__.py", "api = None\n");
    for reach in ["statement", "all"] {
        assert_eq!(found(&p, reach), Vec::<String>::new(), "{reach}");
    }
    p.write("pkg/api/__init__.py", "");
    for reach in ["statement", "all"] {
        assert_eq!(found(&p, reach), ["IMP202"], "{reach}");
    }
}

/// A module that no analyzed file defines is in the layer, or in the independent entry, its name
/// says where a statement names it whole. In `from pkg import api` it may be a name of the package.
#[test]
fn a_module_left_out_is_in_the_layer_of_its_name() {
    let p = layered(
        "layers_left_out",
        "",
        &[
            ("pkg/__init__.py", ""),
            ("pkg/api.py", ""),
            (".hekiignore", "api.py\n"),
        ],
    );
    for (list, reach) in [
        ("layers", "statement"),
        ("layers", "all"),
        ("independent", "statement"),
        ("independent", "all"),
    ] {
        contract(
            &p,
            &format!("{list} = [\"*.api\", \"low\"]\nreach = \"{reach}\""),
        );
        for (import, found) in [
            ("import pkg.api", Some("low.py:1 pkg.api")),
            ("from pkg.api import load", Some("low.py:1 pkg.api.load")),
            ("from pkg import api", None),
        ] {
            p.write("low.py", &format!("{import}\n"));
            let found = found.map(str::to_owned).into_iter().collect();
            assert_eq!(reports(&p), found, "{list}, {reach}: {import}");
        }
    }
}

/// A layer holds modules of the project: a glob of one names no module outside it, for an
/// import, for a walk, and for the entries that would allow one.
#[test]
fn a_layer_holds_no_module_outside_the_project() {
    let layers = "layers = [\"*.path\", \"low\"]";
    let p = layered(
        "layers_outside",
        layers,
        &[
            ("app/path.py", ""),
            ("free.py", "import os.path\n"),
            ("low.py", "import os.path\nimport free\n"),
        ],
    );
    for reach in ["statement", "all", "import-time"] {
        contract(&p, &format!("{layers}\nreach = \"{reach}\""));
        assert_eq!(reports(&p), BTreeSet::new(), "{reach}");
        contract(
            &p,
            &format!(
                "{layers}\nreach = \"{reach}\"\nallow-imports = [\"os.path\"]\n\
                 unused-allowances = \"error\""
            ),
        );
        let (code, _, err) = p.check(&[]);
        assert_eq!(code, 1, "{reach}: {err}");
        assert!(err.contains("entry `os.path`"), "{reach}: {err}");
    }
}

/// An empty package can be imported, so it can be a layer. A namespace package is no module.
#[test]
fn an_empty_package_is_a_layer() {
    let keys = "layers = [\"api.__init__\", \"low\"]";
    let p = layered(
        "layers_empty_package",
        keys,
        &[
            ("api/__init__.py", ""),
            ("api/views.py", "X = 1\n"),
            ("ns/views.py", "X = 1\n"),
            ("low.py", "Y = 1\n"),
        ],
    );
    let (code, out, err) = p.check(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!err.contains("`layers` entry"), "{err}");
    p.write("low.py", "import api\n");
    assert_eq!(Vec::from_iter(reports(&p)), ["low.py:1 api"]);
    let (_, _, err) = p.check(&[]);
    assert!(!err.contains("`layers` entry"), "{err}");
    for (layer, says) in [
        (
            "api",
            "warning: `layers` entry `api` of import-boundaries `app-layers` (from heki.toml:3; contract at heki.toml:1) names only `api/__init__.py`, not the module below it",
        ),
        (
            "ns",
            "error: `layers` entry `ns` of import-boundaries `app-layers` (from heki.toml:3; contract at heki.toml:1) names only the package `ns`, which has no `__init__.py`",
        ),
    ] {
        contract(&p, &format!("layers = [\"{layer}\", \"low\"]"));
        let (_, _, err) = p.check(&[]);
        assert!(err.contains(says), "{err}");
    }
}

/// Walks that reach their budget are of one contract, whichever of its layers they start in: one
/// warning counts the importers of all of them.
#[test]
fn layers_whose_walks_stop_early_warn_once() {
    let p = layered(
        "layers_budget",
        "layers = [\"top\", \"a.*\", \"b.*\", \"none.*\"]\nreach = \"all\"",
        &[("top.py", ""), ("none/x.py", "")],
    );
    let (importers, chain) = (400, 500);
    for m in 0..chain {
        let next = match m + 1 < chain {
            true => format!("import free.m{}\n", m + 1),
            false => "import top\n".to_owned(),
        };
        p.write(&format!("free/m{m}.py"), &next);
    }
    for m in 0..importers {
        p.write(&format!("a/m{m}.py"), "import free.m0\n")
            .write(&format!("b/m{m}.py"), "import free.m0\n");
    }
    let (code, _, err) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{err}");
    assert_eq!(err.matches("before its walks").count(), 1, "{err}");
    let warning = "the `import-boundaries` contract `app-layers` judged 663 of its 801 importers \
                   before its walks reached their budget: the 138 left (`a.m397`, ";
    assert!(err.contains(warning), "{err}");
}

const DOMAINS: &str =
    "independent = [\"org.d00.*\", { modules = [\"org.d01.*\", \"org.shipping.*\"] }]";

/// Two domains, each with a store that needs its own model, and `store` as the text of the first.
fn domains(name: &str, keys: &str, store: &str) -> Project {
    layered(
        name,
        keys,
        &[
            ("org/d00/store.py", store),
            ("org/d00/model.py", "class State:\n    pass\n"),
            (
                "org/d01/store.py",
                "import org.d01.model\nimport org.shipping.box\nimport org.shared\n",
            ),
            ("org/d01/model.py", "class State:\n    pass\n"),
            ("org/d01/api.py", "from org.d01.model import State\n"),
            ("org/shipping/box.py", "import org.d01.store\n"),
            ("org/shared.py", "import json\n"),
        ],
    )
}

/// An import of another entry's module names both entries, in either order of the list.
#[test]
fn independent_entries_may_not_import_each_other() {
    let p = domains(
        "independent_order",
        DOMAINS,
        "import org.d00.model\nfrom org.d01.model import State\n",
    );
    p.write("org/d01/more.py", "import org.d00.model\n");
    let (code, out, err) = p.check(&["--output-format", "full"]);
    assert_eq!(code, 1, "{err}");
    for text in [
        "org/d00/store.py:2:27: IMP201 (import-boundary-violation) [error] `<module>` imports `org.d01.model.State` while `org.d00.store` loads, in `org.d01.*`, which is independent of `org.d00.*`, a forbidden import of `app-layers`",
        "`<module>` imports `org.d00.model` while `org.d01.more` loads, in `org.d00.*`, which is independent of `org.d01.*`, a forbidden import of `app-layers`",
        "= help: import what `allow-imports` lists, or move what both need to a module outside them",
    ] {
        assert!(out.contains(text), "{text}\n{out}");
    }
    let found = diagnostics(&p, &[]);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(
        found[0]["contract_locations"][1]["message"],
        "`independent` entry `{ modules = [\"org.d01.*\", \"org.shipping.*\"] }`"
    );
    // A pair of `exclude` accepts the import.
    contract(
        &p,
        &format!(
            "{DOMAINS}\nexclude = [{{ importer = \"org.d00.store\", imported = \"org.d01.model\" }}]"
        ),
    );
    assert_eq!(
        Vec::from_iter(reports(&p)),
        ["org/d01/more.py:1 org.d00.model"]
    );
}

/// The public interface of an entry (`allow-imports`) is free under each `reach`, with what it
/// loads of its own entry. A chain through code that no entry names is a report.
#[test]
fn the_public_interface_of_an_independent_entry_is_free() {
    for reach in ["statement", "import-time", "all"] {
        let keys = format!("{DOMAINS}\nallow-imports = [\"org.*.api\"]\nreach = \"{reach}\"");
        let p = domains("independent_api", &keys, "import org.d01.api\n");
        let (code, out, err) = p.check(&[]);
        assert_eq!((code, out.as_str()), (0, ""), "{reach}: {err}");
        p.write("org/d00/store.py", "import org.shared\n")
            .write("org/shared.py", "import org.d01.model\n");
        let expected: &[&str] = match reach {
            "statement" => &[],
            _ => &["org/d00/store.py:1 org.d01.model"],
        };
        assert_eq!(Vec::from_iter(reports(&p)), expected, "{reach}");
    }
    // The import of a module runs the packages above it, which the table then allows too.
    let packages = |allowed: &str| {
        let keys = format!("{DOMAINS}\nallow-imports = [{allowed}]\nreach = \"all\"");
        let p = domains("independent_packages", &keys, "import org.d01.api\n");
        p.write("org/__init__.py", "")
            .write("org/d00/__init__.py", "")
            .write("org/d01/__init__.py", "");
        reports(&p)
    };
    assert_eq!(
        Vec::from_iter(packages("\"org.*.api\"")),
        ["org/d00/store.py:1 org.d01"]
    );
    assert!(packages("\"org.*.api\", \"org.d00\", \"org.d01\"").is_empty());
}

/// An import of which heki knows only how the name starts may enter another entry, not the
/// importer's own.
#[test]
fn an_import_that_may_enter_another_independent_entry() {
    let p = domains(
        "independent_open",
        &format!("{DOMAINS}\nunresolved = \"report\"\n\n[lint]\nextend-select = [\"IMP202\"]"),
        "import importlib\n\n\ndef load(name: str):\n    importlib.import_module(\"org.d01.\" + name)\n    importlib.import_module(\"org.d00.\" + name)\n    importlib.import_module(\"org.shared\" + name)\n",
    );
    let found = diagnostics(&p, &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["line"], 5);
    let message = found[0]["message"].as_str().unwrap();
    assert!(
        message.contains("which may be a forbidden import of `app-layers`"),
        "{message}"
    );
}

/// What the configuration of `independent` refuses, beside what it shares with `layers`.
#[test]
fn an_independent_list_that_says_nothing_is_an_error() {
    let two = "independent = [\"org.d00.*\", \"org.d01.*\"]";
    let p = domains("independent_errors", two, "");
    for (keys, what) in [
        ("independent = []".to_owned(), "no entry in `independent`"),
        (
            "independent = [\"org.*\"]".to_owned(),
            "heki.toml:3:1: only one entry in `independent`",
        ),
        (
            "independent = [\"org.*\"]".to_owned(),
            "`independent = [\"pkg.billing.*\", \"pkg.sales.*\"]`",
        ),
        (
            format!("{two}\nlayers = [\"a\", \"b\"]"),
            "`independent` beside `layers`",
        ),
        (
            format!("{two}\nimporters = [\"org.*\"]"),
            "`importers` beside `independent`",
        ),
        (
            format!("{two}\nforbid-imports = [\"json\"]"),
            "`forbid-imports` beside `independent`",
        ),
        (
            format!("{two}\nentry-packages = [\"org.d00\"]"),
            "`entry-packages` beside `independent`",
        ),
        (
            format!("{two}\nrelative-imports = [\"org.d00.*\"]"),
            "`relative-imports` beside `independent`",
        ),
        (
            "independent = [\"<stdlib>\", \"org.*\"]".to_owned(),
            "group `<stdlib>` in import-boundaries.independent",
        ),
    ] {
        contract(&p, &keys);
        let err = error(&p);
        assert!(err.contains(what), "{keys}: {err}");
    }
    p.write(
        "heki.toml",
        &format!("[import-boundaries-defaults]\n{two}\n\n[[import-boundaries]]\nname = \"a\"\n"),
    );
    assert!(error(&p).contains("independent"));
}

/// The entries of `independent` are judged like those of `layers`. A module in two of them is no
/// other entry's module for either, and its own imports are judged as in both.
#[test]
fn an_independent_entry_names_modules_of_its_own() {
    let p = domains(
        "independent_entries",
        "independent = [\"org.d00.*\", \"org.d01.*\", \"org.*.api\", \"org.gone.*\"]",
        "import org.d01.api\n",
    );
    let (code, _, err) = p.check(&[]);
    assert_eq!(code, 1);
    let of = "of import-boundaries `app-layers` (from heki.toml:3; contract at heki.toml:1)";
    for line in [
        format!(
            "error: `independent` entry `org.*.api` {of} names `org.d01.api`, which the entry `org.d01.*` holds already: a module has one entry of `independent`\n"
        ),
        format!(
            "error: `independent` entry `org.gone.*` {of} names no module in the analyzed files\n"
        ),
    ] {
        assert!(err.contains(&line), "{line}\n{err}");
    }
    p.write("org/d01/more.py", "import org.d01.api\n");
    assert_eq!(
        Vec::from_iter(reports(&p)),
        [
            "org/d00/store.py:1 org.d01.api",
            "org/d01/api.py:1 org.d01.model.State"
        ]
    );
}

/// `heki inspect --contracts` counts the modules of each independent entry and those in none, and a
/// contract without a name is named by its entries.
#[test]
fn inspect_counts_the_modules_of_each_independent_entry() {
    let p = domains("independent_inspect", DOMAINS, "");
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!(code, 0, "{err}");
    let listed = "\nIndependent entries of import-boundaries `app-layers`:\n  `org.d00.*`: 2 module(s)\n  `{ modules = [\"org.d01.*\", \"org.shipping.*\"] }`: 4 module(s)\n  in no entry, not judged: 1 module(s) (`org.shared`)\n";
    assert!(out.contains(listed), "{out}");
    let (_, out, _) = p.heki(&["inspect", "--contracts", "--output-format", "json"]);
    let report = serde_json::from_str::<Value>(&out).unwrap()["contracts"][0].clone();
    assert_eq!(report["independent"][1]["modules"], 4);
    assert!(report.get("layers").is_none(), "{report}");
    p.write("heki.toml", &format!("[[import-boundaries]]\n{DOMAINS}\n"))
        .write("org/d00/store.py", "import org.d01.model\n");
    let (_, out, _) = p.check(&[]);
    assert!(
        out.contains("a forbidden import of `org.d00.* +1`"),
        "{out}"
    );
}
