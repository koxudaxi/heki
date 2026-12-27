//! The import walls `heki recommend` draws from the packages and file roles of a project, and
//! `heki init --contracts high` enables: at most one entry layer, one boundary between file roles,
//! one foundation, the private modules, and the test package, each at the edge of its conditions,
//! and three in all.

mod common;

use common::{Project, repo_file};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Modules by path, each with the modules it imports and the number of functions it defines.
#[derive(Default)]
struct Tree(BTreeMap<String, (Vec<String>, usize)>);

impl Tree {
    /// Module `name` (`app.api.r0`), importing `imports` too.
    fn module(&mut self, name: &str, imports: &[String]) -> &mut Self {
        let module = self.0.entry(name.to_owned()).or_default();
        module.0.extend(imports.iter().cloned());
        self
    }

    fn functions(&mut self, name: &str, functions: usize) -> &mut Self {
        self.0.entry(name.to_owned()).or_default().1 = functions;
        self
    }

    fn write(&self, name: &str) -> Project {
        self.write_below("", name)
    }

    /// The modules in files below the folder `dir`.
    fn write_below(&self, dir: &str, name: &str) -> Project {
        let p = Project::new(name);
        for (module, (imports, functions)) in &self.0 {
            let mut text: String = imports.iter().map(|m| format!("import {m}\n")).collect();
            for f in 0..*functions {
                text.push_str(&format!("\n\ndef f{f}() -> None:\n    pass\n"));
            }
            p.write(&format!("{dir}{}.py", module.replace('.', "/")), &text);
        }
        p
    }

    /// Each wall `heki recommend` shows, as its form, and how many imports cross it.
    fn walls(&self, name: &str) -> Vec<(String, usize)> {
        let report = recommended(&self.write(name));
        (report["import_walls"]["walls"].as_array().unwrap().iter())
            .map(|w| {
                let crossings = w["crossings"].as_array().unwrap().len();
                (w["form"].as_str().unwrap().to_owned(), crossings)
            })
            .collect()
    }
}

/// `prefix0`, `prefix1`, ... of `n` modules.
fn names(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i}")).collect()
}

/// Reports of seven rules `heki recommend` offers: `MUT106`, `EFF107` and `MUT107`, which it
/// enables, and `MUT101`, `EFF105`, `OPT110` and `OPT120`, whose reports are exact.
const RULES: &str = "\
import asyncio
from functools import cached_property


def total_and_count(rows):
    items = (r for r in rows)
    total = sum(items)
    count = len(list(items))
    return total, count


async def work():
    await asyncio.sleep(1)


async def start():
    task = asyncio.create_task(work())
    await asyncio.sleep(0)


class Point:
    def __init__(self, x):
        self.x = x

    def __hash__(self):
        return hash(self.x)

    def move(self, dx):
        self.x += dx


class Basket:
    def __init__(self, price: int) -> None:
        self.price = price

    @cached_property
    def total(self) -> int:
        return self.price + 1

    def reprice(self, price: int) -> int:
        before = self.total
        self.price = price
        return before


async def first() -> str:
    with open(\"a.txt\") as f:
        return f.read()
";

/// The report of `heki recommend`, which its published schema accepts.
fn recommended(p: &Project) -> Value {
    let (code, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    let report = serde_json::from_str(&stdout).unwrap();
    let schema = serde_json::from_str(&repo_file("docs/schemas/recommend-4.json")).unwrap();
    assert_eq!(common::schema::errors(&schema, &report), [""; 0]);
    report
}

fn concise(p: &Project) -> (i32, String) {
    let (code, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    (code, stdout)
}

/// `app.main` imports the `routes` modules of `app.api`, which make `imports` imports of the ten
/// modules of `app.services` and `app.stores`.
fn entry(routes: usize, imports: usize) -> Tree {
    let mut tree = Tree::default();
    let api = names("app.api.r", routes);
    let below = [names("app.services.s", 5), names("app.stores.t", 5)].concat();
    tree.module("app.main", &api);
    for name in &below {
        tree.module(name, &[]);
    }
    for i in 0..imports {
        // The k-th import of a route is of the k-th module from the route's own place on.
        let (route, k) = (i % routes, i / routes);
        tree.module(&api[route], &below[(route + k) % 10..][..1]);
    }
    tree
}

/// `features` packages of `app`, each with a `repository` defining a function and a `service`
/// that imports it; the first `more` services import a second repository.
fn roles(features: usize, more: usize) -> Tree {
    let mut tree = Tree::default();
    for f in 0..features {
        let repository = format!("app.f{f}.repository");
        tree.functions(&repository, 1);
        let mut imports = vec![repository];
        if f < more {
            imports.push(format!("app.f{}.repository", (f + 1) % features));
        }
        tree.module(&format!("app.f{f}.service"), &imports);
    }
    tree
}

/// `app.core`, of three modules defining `functions` functions, used by `users` modules of three
/// packages, beside `others` modules that use nothing.
fn foundation(users: usize, others: usize, functions: usize) -> Tree {
    let mut tree = Tree::default();
    tree.functions("app.core.a", functions)
        .module("app.core.b", &[])
        .module("app.core.c", &[]);
    for u in 0..users {
        let user = format!("app.p{}.u{u}", u % 3);
        tree.module(&user, &["app.core.a".to_owned()]);
    }
    for name in names("app.other.o", others) {
        tree.module(&name, &[]);
    }
    tree
}

/// `app.core._impl`, imported by `inside` modules of `app.core`, beside a module that imports none.
fn private(inside: usize) -> Tree {
    let mut tree = Tree::default();
    tree.module("app.core._impl", &[])
        .module("app.cli.run", &[]);
    for name in names("app.core.a", inside) {
        tree.module(&name, &["app.core._impl".to_owned()]);
    }
    tree
}

/// `program` modules of `app`, and `tests` test modules in `top` that import the first.
fn tested(top: &str, program: usize, tests: usize) -> Tree {
    let mut tree = Tree::default();
    for name in names("app.m", program) {
        tree.module(&name, &[]);
    }
    for name in names(&format!("{top}.test_"), tests) {
        tree.module(&name, &["app.m0".to_owned()]);
    }
    tree
}

/// The configuration `heki init --contracts high` writes in `p`.
fn enabled(p: &Project) -> String {
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    p.read("heki.toml")
}

fn clean(form: &str) -> Vec<(String, usize)> {
    vec![(form.to_owned(), 0)]
}

#[test]
fn an_entry_layer_is_enabled_and_holds_modules_added_later() {
    let p = entry(5, 20).write("walls_entry");
    p.write("pyproject.toml", "[project]\nname = \"shop\"\n");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "\nheki.toml enables the 1 contract(s) the code keeps with high confidence (1 \
             import-boundaries), and heki check fails on a change that breaks one. Look over \
             them before you commit heki.toml.\n"
        ),
        "{stderr}"
    );
    let config = p.read("heki.toml");
    assert!(
        config.ends_with(
            "\n[[import-boundaries]]\nname = \"imports of app.api.*\"\nimporters = [\"app.*\"]\n\
             exclude = [\"app.api.*\", \"app.main\"]\nforbid-imports = [\"app.api.*\"]\n\
             message = \"in `app`, only itself and `app.main` may import `app.api.*`, which builds on the \
             rest of `app`: move what both sides need into a module below them, or ask a \
             maintainer to change this contract\"\n"
        ),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    // A module added beside the layer that uses what lies below it keeps the wall.
    p.write("app/jobs/nightly.py", "import app.services.s0\n");
    p.write("app/api/r9.py", "import app.api.r0\nimport app.stores.t0\n");
    assert_eq!(concise(&p), (0, String::new()));
    p.write("app/jobs/nightly.py", "import app.api.r0\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.starts_with("app/jobs/nightly.py:1:8: IMP201 ") && stdout.lines().count() == 1,
        "{stdout}"
    );
}

#[test]
fn a_wall_says_which_package_it_judges_when_others_import_the_layer_too() {
    // `cli`, outside `app`, imports the layer: the wall judges the modules of `app` alone.
    let mut tree = entry(5, 20);
    tree.module("cli.run", &["app.api.r0".to_owned()]);
    let p = tree.write("walls_outside_entry");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config
            .contains("\nmessage = \"in `app`, only itself and `app.main` may import `app.api.*`"),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    // What a foundation or a role imports from outside `app` is not judged, and its text says so.
    let mut tree = foundation(20, 0, 10);
    tree.module("cli.run", &["app.core.a".to_owned()])
        .module("app.core.b", &["cli.names".to_owned()])
        .module("cli.names", &[]);
    let report = recommended(&tree.write("walls_outside_foundation"));
    let wall = &report["import_walls"]["walls"][0];
    assert_eq!(
        wall["keeps"],
        "`app.core.*` imports only itself from `app`, which builds on it"
    );
    assert_eq!(wall["crossings"], serde_json::json!([]));
}

#[test]
fn an_entry_layer_makes_twenty_imports_of_half_the_packages_or_a_hundred() {
    assert_eq!(entry(5, 20).walls("walls_entry_20"), clean("entry"));
    assert_eq!(entry(5, 19).walls("walls_entry_19"), []);
    // Four modules beside it: it reaches two of the seven other places.
    let beside = |mut tree: Tree| {
        for name in names("app.x", 4) {
            tree.module(&name, &[]);
        }
        tree
    };
    assert_eq!(beside(entry(5, 50)).walls("walls_entry_narrow"), []);
    assert_eq!(beside(entry(11, 99)).walls("walls_entry_99"), []);
    assert_eq!(
        beside(entry(11, 100)).walls("walls_entry_100"),
        clean("entry")
    );
}

#[test]
fn an_entry_layer_is_a_package_the_program_loads_and_that_reaches_several_places() {
    // Two importing modules of the layer are not three.
    let mut tree = entry(2, 20);
    tree.module("app.api.r2", &[]);
    assert_eq!(tree.walls("walls_entry_reaching"), []);
    // One in six of its modules is imported: the others are scripts.
    let mut tree = entry(5, 20);
    tree.0.get_mut("app.main").unwrap().0.truncate(1);
    assert_eq!(tree.walls("walls_entry_used"), clean("entry"));
    tree.module("app.api.r5", &[]);
    assert_eq!(tree.walls("walls_entry_unused"), []);
    // It imports only one other package.
    let mut tree = entry(5, 0);
    for route in names("app.api.r", 5) {
        tree.module(&route, &names("app.services.s", 5));
    }
    assert_eq!(tree.walls("walls_entry_one_package"), []);
    // Four entry layers, each making a hundred imports, are features beside each other; three
    // are not.
    let layers = |n: usize| {
        let mut tree = entry(10, 100);
        let below = [names("app.services.s", 5), names("app.stores.t", 5)].concat();
        for layer in 1..n {
            for route in names(&format!("app.api{layer}.r"), 10) {
                tree.module(&route, &below);
                tree.module("app.main", &[route]);
            }
        }
        tree
    };
    let entries = |walls: Vec<(String, usize)>| walls.iter().filter(|w| w.0 == "entry").count();
    assert_eq!(entries(layers(3).walls("walls_entry_three")), 1);
    assert_eq!(entries(layers(4).walls("walls_entry_four")), 0);
}

#[test]
fn a_small_package_the_layer_does_not_import_assembles_the_program() {
    let assembled = |boot: usize| {
        let mut tree = entry(5, 20);
        for name in names("app.boot.b", boot) {
            tree.module(&name, &[]);
        }
        tree.module("app.boot.b0", &["app.api.r0".to_owned()]);
        tree
    };
    assert_eq!(assembled(3).walls("walls_boot_3"), clean("entry"));
    let crossed = vec![("entry".to_owned(), 1)];
    assert_eq!(assembled(4).walls("walls_boot_4"), crossed);
    // The layer imports it too, so it lies beside the layer.
    let mut tree = assembled(3);
    tree.module("app.api.r0", &["app.boot.b0".to_owned()]);
    assert_eq!(tree.walls("walls_boot_back"), crossed);
    // The root package may import it; with a third module the table would be long.
    let mut tree = entry(5, 20);
    tree.module("app.__init__", &["app.api.r0".to_owned()]);
    assert_eq!(tree.walls("walls_entry_root"), clean("entry"));
    tree.module("app.wsgi", &["app.api.r0".to_owned()]);
    assert_eq!(tree.walls("walls_entry_long"), []);
}

#[test]
fn a_file_role_never_imports_the_roles_importing_it() {
    let p = roles(10, 10).write("walls_role");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config.ends_with(
            "\n[[import-boundaries]]\nname = \"imports in app.*.repository\"\n\
             importers = [\"app.*.repository\"]\nforbid-imports = [\"app.*.service\"]\n\
             message = \"`app.*.repository` never imports `app.*.service`, which build on it: \
             move the code that needs both to the importing side, or pass the value in, or ask a \
             maintainer to change this contract\"\n"
        ),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    // A new feature is held by the wall, whichever way its modules import each other.
    p.write("app/new/service.py", "import app.new.repository\n")
        .write("app/new/repository.py", "import app.f0.repository\n");
    assert_eq!(concise(&p), (0, String::new()));
    p.write("app/new/service.py", "")
        .write("app/new/repository.py", "import app.new.service\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.starts_with("app/new/repository.py:1:8: IMP201 "),
        "{stdout}"
    );
}

#[test]
fn a_role_wall_needs_ten_modules_of_each_role_with_code_and_twenty_imports() {
    assert_eq!(roles(10, 10).walls("walls_role_10"), clean("role"));
    assert_eq!(roles(10, 9).walls("walls_role_19"), []);
    assert_eq!(roles(9, 9).walls("walls_role_9"), []);
    // Fewer functions than modules: the role is configuration.
    let mut tree = roles(10, 10);
    tree.functions("app.f0.repository", 0);
    assert_eq!(tree.walls("walls_role_empty"), []);
    // The imports of four modules only, however many they are.
    let mut tree = roles(10, 0);
    for service in 0..10 {
        tree.0
            .insert(format!("app.f{service}.service"), (vec![], 0));
    }
    let repositories: Vec<String> = (0..10).map(|f| format!("app.f{f}.repository")).collect();
    for service in 0..4 {
        tree.module(&format!("app.f{service}.service"), &repositories);
    }
    assert_eq!(tree.walls("walls_role_four"), []);
}

#[test]
fn a_role_wall_forbids_the_three_roles_importing_it_most() {
    let mut tree = roles(10, 10);
    // `view` imports it 23 times, `api` 22 times, `task` 21 times, and `service` 20 times.
    for (role, imports) in [("task", 21), ("api", 22), ("view", 23)] {
        for i in 0..imports {
            let repository = format!("app.f{}.repository", (i + i / 10) % 10);
            tree.module(&format!("app.f{}.{role}", i % 10), &[repository]);
        }
    }
    let report = recommended(&tree.write("walls_role_three"));
    let wall = &report["import_walls"]["walls"][0];
    assert_eq!(
        wall["entry"]["forbid-imports"],
        serde_json::json!(["app.*.view", "app.*.api", "app.*.task"])
    );
    assert_eq!(
        (&wall["modules"], &wall["evidence"]),
        (&10.into(), &66.into())
    );
    // Three roles of five modules, which import it more often, are no roles of a wall and take no
    // place of one.
    let mut tree = roles(10, 10);
    for role in ["job", "page", "view"] {
        for i in 0..25 {
            let repository = format!("app.f{}.repository", (i + i / 5) % 10);
            tree.module(&format!("app.f{}.{role}", i % 5), &[repository]);
        }
    }
    let wall = &recommended(&tree.write("walls_role_small"))["import_walls"]["walls"][0];
    assert_eq!(
        wall["entry"]["forbid-imports"],
        serde_json::json!(["app.*.service"])
    );
}

#[test]
fn a_foundation_imports_nothing_else_of_the_project() {
    let p = foundation(20, 58, 10).write("walls_foundation");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(
        config.ends_with(
            "\n[[import-boundaries]]\nname = \"imports in app.core.*\"\n\
             importers = [\"app.core.*\"]\nallow-imports = [\"app.core.*\"]\n\
             forbid-imports = [\"app.*\"]\nmessage = \"`app.core.*` imports only itself from \
             `app`, which builds on it: move the code that needs more into the modules using it, \
             or ask a maintainer to change this contract\"\n"
        ),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    p.write("app/core/new.py", "import app.core.a\nimport json\n");
    assert_eq!(concise(&p), (0, String::new()));
    p.write("app/core/new.py", "import app.p0.u0\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.starts_with("app/core/new.py:1:8: IMP201 "),
        "{stdout}"
    );
}

#[test]
fn a_foundation_has_twenty_users_or_a_third_of_the_others_and_ten_functions() {
    // The others are the users and the modules beside them.
    assert_eq!(
        foundation(20, 58, 10).walls("walls_users_20"),
        clean("foundation")
    );
    assert_eq!(foundation(19, 39, 10).walls("walls_users_19"), []);
    assert_eq!(
        foundation(19, 38, 10).walls("walls_users_third"),
        clean("foundation")
    );
    assert_eq!(foundation(20, 0, 9).walls("walls_functions_9"), []);
    assert_eq!(
        foundation(5, 0, 10).walls("walls_users_5"),
        clean("foundation")
    );
    assert_eq!(foundation(4, 0, 10).walls("walls_users_4"), []);
    // Users in two packages only.
    let mut tree = foundation(0, 0, 10);
    for u in 0..20 {
        tree.module(&format!("app.p{}.u{u}", u % 2), &["app.core.a".to_owned()]);
    }
    assert_eq!(tree.walls("walls_two_packages"), []);
}

#[test]
fn a_foundation_may_import_two_other_places_of_less_than_a_third_of_the_project() {
    let with_below = |places: usize| {
        let mut tree = foundation(20, 0, 10);
        for place in names("app.q", places) {
            tree.module("app.core.b", &[format!("{place}.a")])
                .module(&format!("{place}.a"), &[])
                .module(&format!("{place}.b"), &[]);
        }
        tree
    };
    let mut tree = with_below(2);
    // Two modules of a package: it is named whole.
    tree.module("app.core.c", &["app.q1.b".to_owned()]);
    let report = recommended(&tree.write("walls_below_2"));
    let wall = &report["import_walls"]["walls"][0];
    assert_eq!(
        wall["entry"]["allow-imports"],
        serde_json::json!(["app.core.*", "app.q0.a", "app.q1.*"])
    );
    assert_eq!(
        wall["keeps"],
        "`app.core.*` imports only itself and `app.q0.a` and `app.q1.*` from `app`, which builds \
         on it"
    );
    assert_eq!(with_below(3).walls("walls_below_3"), []);
    // A package of a third of the project is no small place.
    let large = |modules: usize| {
        let mut tree = foundation(20, 0, 10);
        for name in names("app.q.m", modules) {
            tree.module(&name, &[]);
        }
        tree.module("app.core.b", &names("app.q.m", 2));
        tree
    };
    assert_eq!(large(11).walls("walls_below_third"), clean("foundation"));
    assert_eq!(large(12).walls("walls_below_more"), []);
}

#[test]
fn a_wall_imports_in_up_to_three_files_cross_is_written_commented_out_with_them() {
    let crossed = |crossings: usize, imports: usize| {
        let mut tree = entry(5, imports);
        for i in 0..crossings {
            tree.module(&format!("app.services.s{i}"), &["app.api.r0".to_owned()]);
        }
        tree
    };
    let near = |form: &str, n: usize| vec![(form.to_owned(), n)];
    assert_eq!(crossed(3, 30).walls("walls_near_3"), near("entry", 3));
    assert_eq!(crossed(3, 29).walls("walls_near_29"), []);
    assert_eq!(crossed(4, 50).walls("walls_near_4"), []);
    // Four imports in one file cross it in one file.
    let mut tree = entry(5, 50);
    tree.module("app.services.s0", &names("app.api.r", 4));
    assert_eq!(tree.walls("walls_near_one_file"), near("entry", 4));
    let mut tree = roles(20, 20);
    let services: Vec<String> = (0..4).map(|f| format!("app.f{f}.service")).collect();
    tree.module("app.f9.repository", &services);
    assert_eq!(tree.walls("walls_near_role"), near("role", 4));
    let mut tree = foundation(40, 0, 10);
    tree.module("app.core.b", &names("app.p0.u", 1)[..]).module(
        "app.core.b",
        &["app.p1.u1", "app.p1.u4", "app.p2.u2"].map(str::to_owned),
    );
    assert_eq!(tree.walls("walls_near_foundation"), near("foundation", 4));
    let p = crossed(2, 20).write("walls_near");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    let keeping = "in `app`, only itself and `app.main` may import `app.api.*`, which builds on \
                   the rest of `app`, but for 2 import(s):\n  app/services/s0.py:1 imports \
                   app.api.r0\n  app/services/s1.py:1 imports app.api.r0\nTo keep it, move what \
                   both sides need into a module below them; `heki recommend` then proposes its \
                   table with every key it needs.\n";
    let above: String = keeping.lines().map(|l| format!("# {l}\n")).collect();
    assert!(
        config.contains(&format!("{above}# [[import-boundaries]]\n")),
        "{config}"
    );
    let said =
        format!("\nNo wall is enabled: the code keeps none heki recommend found.\n{keeping}");
    assert!(stderr.contains(&said), "{stderr}");
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn a_nearly_kept_wall_is_proposed_with_the_keys_it_needs_once_nothing_crosses_it() {
    // The package is below a source root, and the configuration selects other rules, which leaves
    // the rule of a declared wall on.
    let mut tree = entry(5, 20);
    tree.module("app.services.s0", &["app.api.r0".to_owned()]);
    let p = tree.write_below("backend/", "walls_near_recommend");
    let config = "[lint]\nselect = [\"EFF101\"]\n";
    p.write("heki.toml", config);
    let (code, stdout, stderr) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(
            "\nImport walls (from the package structure)\n  in `app`, only itself and `app.main` \
             may import `app.api.*`, which builds on the rest of `app`\n    judges 10 module(s); \
             20 import(s) go the other way\n      backend/app/services/s0.py:1 imports \
             app.api.r0\n    To keep it, move what both sides need into a module below them; \
             `heki recommend` then proposes its table with every key it needs.\n    \
             [[import-boundaries]]\n    name = \"imports of app.api.*\"\n"
        ),
        "{stdout}"
    );
    // The default text names the first import, and the object holds the keys to add.
    let screen = |p: &Project| p.heki(&["recommend"]).1;
    let crossed = "\nWalls between packages\n  in `app`, only itself and `app.main` may import \
                   `app.api.*`, which builds on the rest of `app`\n    1 import(s) cross it: \
                   backend/app/services/s0.py:1\n";
    assert!(screen(&p).contains(crossed), "{}", screen(&p));
    let block = |p: &Project| -> String {
        let report = recommended(p);
        report["config_toml"].as_str().unwrap().to_owned()
    };
    assert!(!block(&p).contains("import-boundaries"));
    p.write("backend/app/services/s1.py", "import app.api.r0\n");
    let two = "    2 import(s) cross it: backend/app/services/s0.py:1 and 1 more\n";
    assert!(screen(&p).contains(two), "{}", screen(&p));
    p.write("backend/app/services/s1.py", "");
    p.write("backend/app/services/s0.py", "");
    let proposed = block(&p);
    // The screen shows the same keys, which have no other contract here.
    let shown = screen(&p);
    let keys = shown.split_once("keys to add or change\n").unwrap().1;
    let keys: String = (keys.lines())
        .take_while(|line| !line.starts_with("heki "))
        .map(|line| format!("{}\n", line.strip_prefix("  ").unwrap_or(line)))
        .collect();
    assert_eq!(keys.trim_end(), proposed.trim_end());
    assert!(proposed.contains("src = [\"backend\"]"), "{proposed}");
    assert!(!proposed.contains("IMP201"), "{proposed}");
    p.write("heki.toml", &proposed);
    assert_eq!(concise(&p), (0, String::new()));
    p.write("backend/app/services/s0.py", "import app.api.r0\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.starts_with("backend/app/services/s0.py:1:8: IMP201 "),
        "{stdout}"
    );
}

#[test]
fn an_import_a_comment_hides_crosses_the_wall() {
    let p = entry(5, 20).write("walls_suppressed");
    p.write(
        "app/services/s0.py",
        "import app.api.r0  # heki: ignore[IMP201]\n",
    );
    let wall = &recommended(&p)["import_walls"]["walls"][0];
    assert_eq!(wall["crossings"][0]["path"], "app/services/s0.py");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!p.read("heki.toml").contains("\n[[import-boundaries]]"));
}

#[test]
fn a_wall_with_a_name_the_project_reads_two_ways_is_rejected() {
    // `app.foo.bar` is a module, and `app.foo` binds the function `bar` of it.
    let mut tree = foundation(20, 0, 10);
    tree.module("app.core.b", &["app.foo.bar".to_owned()]);
    let p = tree.write("walls_two_readings");
    p.write("app/foo/__init__.py", "from .bar import bar\n")
        .write("app/foo/bar.py", "def bar() -> None:\n    pass\n");
    let rejected = "`app.core.*` imports only itself and `app.foo.bar` from `app`, which builds \
                    on it: import-boundaries.allow-imports entry `app.foo.bar` names both the \
                    module `app.foo.bar` and the name `bar` the package `app.foo` binds";
    let report = recommended(&p);
    let walls = &report["import_walls"];
    assert_eq!(walls["walls"], serde_json::json!([]));
    assert_eq!(walls["rejected"], serde_json::json!([rejected]));
    let content = report["content"].as_str().unwrap();
    assert!(
        content.contains("\n  None to add: 1 rejected, heki recommend --all says why\n"),
        "{content}"
    );
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains(rejected), "{stderr}");
    assert_eq!(concise(&p), (0, String::new()));
}

#[test]
fn no_wall_is_proposed_where_the_configuration_changes_what_it_reports() {
    let p = foundation(20, 0, 10).write("walls_withheld");
    let own = "[[import-boundaries]]\nname = \"own\"\nimporters = [\"app.p0.*\"]\n\
               forbid-imports = [\"app.p1.*\"]\n";
    for (config, why) in [
        (
            "[lint]\nignore = [\"IMP201\"]\n".to_owned(),
            "the configuration ignores IMP201",
        ),
        (
            "[import-boundaries-defaults]\nunresolved = \"report\"\n".to_owned(),
            "`import-boundaries-defaults` changes what a contract judges",
        ),
    ] {
        p.write("heki.toml", &config);
        let report = recommended(&p);
        assert_eq!(report["import_walls"], Value::Null, "{config}");
        let note = format!("{why}, so no import-boundaries contract is proposed");
        let notes = report["notes"].as_array().unwrap();
        assert!(notes.iter().any(|n| *n == note), "{notes:?}");
    }
    // A wall whose reports are hidden is rejected, whatever becomes of the others.
    p.write(
        "heki.toml",
        "[lint.per-file-ignores]\n\"app/core/a.py\" = [\"IMP\"]\n",
    );
    let walls = &recommended(&p)["import_walls"];
    assert_eq!(walls["walls"], json!([]));
    let rejected = walls["rejected"][0].as_str().unwrap();
    let why = ": `per-file-ignores` hides IMP201 in app/core/a.py";
    assert!(rejected.ends_with(why), "{rejected}");
    // What hides no crossing of a wall withholds none.
    for config in [
        "[lint.per-file-ignores]\n\"tests/**\" = [\"IMP\"]\n",
        own,
        "[lint]\nselect = [\"EFF101\"]\n",
        &format!("[lint]\nselect = [\"EFF101\"]\n\n{own}"),
    ] {
        p.write("heki.toml", config)
            .write("tests/test_a.py", "import app.core.a\n");
        let walls = &recommended(&p)["import_walls"]["walls"];
        assert_eq!(walls.as_array().unwrap().len(), 1, "{config}");
    }
}

#[test]
fn recommend_puts_a_kept_wall_in_the_block_and_leaves_out_a_declared_one() {
    let p = foundation(20, 0, 10).write("walls_recommend");
    p.write("heki.toml", "[lint]\nselect = [\"EFF101\"]\n");
    let (code, stdout, stderr) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains(
            "  `app.core.*` imports only itself from `app`, which builds on it\n    judges 3 \
             module(s); 20 module(s) use it\n"
        ),
        "{stdout}"
    );
    let report = recommended(&p);
    let wall = &report["import_walls"]["walls"][0];
    assert_eq!(report["config"]["import-boundaries"][0], wall["entry"]);
    let block = report["config_toml"].as_str().unwrap();
    assert!(block.contains(wall["toml"].as_str().unwrap()), "{block}");
    // The rule of a declared wall runs whatever `select` names.
    assert!(!block.contains("IMP201"), "{block}");
    // With the wall declared, it is not proposed again, and nothing says there is none.
    p.write("heki.toml", wall["toml"].as_str().unwrap());
    let report = recommended(&p);
    assert_eq!(report["import_walls"]["walls"], serde_json::json!([]));
    assert_eq!(report["import_walls"]["declared"], 1);
    let content = report["content"].as_str().unwrap();
    assert!(
        content.contains(
            "\nWalls between packages\n  None to add: the configuration declares 1 already\n"
        ),
        "{content}"
    );
    // Accepting the imports the wall allows says the same, accepting others does not.
    for (accepts, declared) in [
        (
            "exclude = [{ importer = \"app.core.*\", imported = \"app.core.*\" }]",
            1,
        ),
        (
            "exclude = [{ importer = \"app.core.*\", imported = \"app.p0.*\" }]",
            0,
        ),
        ("allow-imports = [\"app.core.*\", \"app.p0.*\"]", 0),
    ] {
        let table = "[[import-boundaries]]\nname = \"own\"\nimporters = [\"app.core.*\"]\n\
                     forbid-imports = [\"app.*\"]\n";
        p.write("heki.toml", &format!("{table}{accepts}\n"));
        let report = recommended(&p);
        assert_eq!(report["import_walls"]["declared"], declared, "{accepts}");
    }
}

#[test]
fn without_a_wall_init_says_what_it_looked_for() {
    let p = entry(5, 19).write("walls_none");
    p.write("pyproject.toml", "[project]\nname = \"shop\"\n");
    let none = "the imports of shop show no package that only the top of the project uses, \
                none that the rest builds on, no private modules that stay inside their packages, \
                and no test package the program leaves alone. Declare the walls you intend: \
                https://heki.koxudaxi.dev/adoption/#a-layered-application\n";
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let said = format!("\nNo wall is enabled: {none}");
    assert!(stderr.contains(&said), "{stderr}");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--force"]);
    assert_eq!(code, 0, "{stderr}");
    let said = format!("\nNo wall is proposed: {none}");
    assert!(stderr.contains(&said), "{stderr}");
    let (code, stdout, stderr) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains(&format!("\n  None: {none}")), "{stdout}");
    // A project without a name or a package holding it.
    let q = Project::new("walls_none_unnamed");
    q.write("pyproject.toml", "")
        .write("a.py", "")
        .write("b.py", "");
    let (_, stdout, _) = q.heki(&["recommend", "--all"]);
    assert!(
        stdout.contains("None: the imports of the project show"),
        "{stdout}"
    );
}

#[test]
fn a_wall_code_beside_the_program_crosses_is_rejected() {
    let mut tree = entry(5, 20);
    for name in names("app.examples.e", 4) {
        tree.module(&name, &["app.api.r0".to_owned()]);
    }
    let p = tree.write("walls_samples");
    let rejected = "in `app`, only itself and `app.main` may import `app.api.*`, which builds on the rest \
                    of `app`: IMP201 reports app/examples/e0.py:1";
    let report = recommended(&p);
    assert_eq!(report["import_walls"]["walls"], serde_json::json!([]));
    assert_eq!(
        report["import_walls"]["rejected"],
        serde_json::json!([rejected])
    );
    let (_, all, _) = p.heki(&["recommend", "--all"]);
    assert!(all.contains(&format!("  Rejected: {rejected}\n")), "{all}");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(&format!("\nheki recommend rejected a wall: {rejected}\n")),
        "{stderr}"
    );
    assert!(!p.read("heki.toml").contains("import-boundaries"));
}

#[test]
fn a_table_heki_check_refuses_is_not_proposed() {
    // The entry the boundaries take from the defaults names nothing.
    let mut tree = foundation(20, 0, 0);
    tree.functions("app.core.b", 7);
    let p = tree.write("walls_refused");
    p.write(
        "app/core/a.py",
        "async def f0() -> int:\n    return f1()\n\n\ndef f1() -> int:\n    return 1\n\n\n\
         def f2() -> int:\n    return 2\n",
    );
    let config = "[effect-boundaries-defaults]\nallow-calls = [\"app.gone.f\"]\n";
    p.write("heki.toml", config);
    let kinds = |report: &Value| {
        let contracts = report["contracts"].as_array().unwrap().iter();
        contracts
            .filter(|c| c["kind"] == "effect-boundaries")
            .count()
    };
    // An entry of those keys only warns, unless the configuration makes it an error.
    let report = recommended(&p);
    assert!(kinds(&report) > 0);
    // An entry of the project's own contract is listed as one that matches nothing.
    let own = "\n[[effect-boundaries]]\nscopes = [\"app.gone\"]\nforbid = [\"blocking\"]\n";
    p.write("heki.toml", &format!("{config}{own}"));
    let report = recommended(&p);
    assert_eq!(report["unmatched_entries"][0]["entry"], "app.gone");
    assert!(!report["notes"].to_string().contains("not proposed"));
    let strict = format!("[lint]\nunmatched-contract-entries = \"error\"\n\n{config}");
    p.write("heki.toml", &strict);
    let report = recommended(&p);
    assert_eq!(kinds(&report), 0);
    let notes = report["notes"].to_string();
    assert!(
        notes.contains("not proposed, since heki check would refuse it: `allow-calls` entry"),
        "{notes}"
    );
}

#[test]
fn the_walls_are_of_the_package_holding_the_program_or_of_several_at_the_top() {
    // `lib.app` holds everything: it is the root, not `lib`.
    let renamed = |tree: Tree, to: &str| {
        let rename = |m: &str| m.replacen("app", to, 1);
        let modules = tree.0.into_iter().map(|(name, (imports, functions))| {
            let imports = imports.iter().map(|m| rename(m)).collect();
            (rename(&name), (imports, functions))
        });
        Tree(modules.collect())
    };
    let report = recommended(&renamed(entry(5, 20), "lib.app").write("walls_nested"));
    let wall = &report["import_walls"]["walls"][0]["entry"];
    assert_eq!(wall["importers"], serde_json::json!(["lib.app.*"]));
    assert_eq!(
        wall["exclude"],
        serde_json::json!(["lib.app.api.*", "lib.app.main"])
    );
    // A package whose name only begins like that of a test is the project's own code.
    let named = renamed(entry(5, 20), "testcontainers");
    assert_eq!(named.walls("walls_test_prefix"), clean("entry"));
    // Packages beside each other at the top, with the scripts and tests beside them left out.
    let at_the_top = |tree: Tree| {
        let top = |m: &str| m.trim_start_matches("app.").to_owned();
        let modules = tree.0.into_iter().map(|(name, (imports, functions))| {
            let imports = imports.iter().map(|m| top(m)).collect();
            (top(&name), (imports, functions))
        });
        Tree(modules.collect())
    };
    let mut flat = at_the_top(foundation(20, 0, 10));
    for name in [names("scripts.s", 40), names("tests.test_t", 40)].concat() {
        flat.module(&name, &["core.a".to_owned()]);
    }
    let report = recommended(&flat.write("walls_flat"));
    assert_eq!(report["import_walls"]["modules"], 23);
    let wall = &report["import_walls"]["walls"][0];
    assert_eq!(
        wall["entry"]["forbid-imports"],
        serde_json::json!(["<project>"])
    );
    assert_eq!(
        wall["keeps"],
        "`core.*` imports only itself from the project, which builds on it"
    );
    assert_eq!(wall["crossings"], serde_json::json!([]));
    let report = recommended(&at_the_top(roles(10, 10)).write("walls_flat_role"));
    let wall = &report["import_walls"]["walls"][0]["entry"];
    assert_eq!(wall["importers"], serde_json::json!(["*.repository"]));
    assert_eq!(wall["forbid-imports"], serde_json::json!(["*.service"]));
    // An entry wall without `importers` judges every module, so it needs the source root that
    // names them.
    let p = at_the_top(entry(5, 20)).write_below("backend/", "walls_flat_src");
    let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{stderr}");
    let config = p.read("heki.toml");
    assert!(config.contains("\nsrc = [\"backend\"]\n"), "{config}");
    assert!(
        config.contains("\nexclude = [\"api.*\", \"main\"]\nforbid-imports = [\"api.*\"]\n"),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    p.write("backend/services/s0.py", "import api.r0\n");
    assert_eq!(concise(&p).0, 1);
}

#[test]
fn imports_that_never_run_are_no_evidence() {
    let p = entry(5, 0).write("walls_type_checking");
    for route in 0..5 {
        let imports: String = (0..4)
            .map(|k| format!("    import app.{}{k}\n", ["services.s", "stores.t"][k % 2]))
            .collect();
        let text = format!("from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n{imports}");
        p.write(&format!("app/api/r{route}.py"), &text);
    }
    assert_eq!(
        recommended(&p)["import_walls"]["walls"],
        serde_json::json!([])
    );
}

#[test]
fn an_effect_wall_is_written_commented_out_and_checks_once_enabled() {
    // The package holds tests, and its `__init__.py` no code, or it has none.
    for (name, dir, package, init) in [
        ("walls_empty_init", "shop/api", "shop.api", true),
        ("walls_namespace", "plugins/billing", "billing", false),
    ] {
        let p = Project::new(name);
        p.write("pyproject.toml", "[project]\nname = \"shop\"\n")
            .write(
                &format!("{dir}/orders.py"),
                &format!(
                    "from {package}.pricing import total\n\n\nasync def create(p: list[float]) -> \
                     float:\n    return total(p)\n\n\nasync def preview(p: list[float]) -> \
                     float:\n    return total(p) * 1.1\n"
                ),
            )
            .write(
                &format!("{dir}/pricing.py"),
                "def total(p: list[float]) -> float:\n    return sum(p)\n",
            )
            .write(
                &format!("{dir}/tests/test_orders.py"),
                &format!(
                    "import asyncio\n\nfrom {package}.orders import create\n\n\ndef \
                     test_create() -> None:\n    assert asyncio.run(create([1.0])) == 1.0\n"
                ),
            );
        if init {
            p.write(&format!("{dir}/__init__.py"), "")
                .write("shop/__init__.py", "")
                .write(&format!("{dir}/tests/__init__.py"), "");
        }
        p.write(
            if init {
                "shop/jobs.py"
            } else {
                "plugins/sync/jobs.py"
            },
            "import requests\n\n\ndef sync() -> None:\n    requests.get(\"https://x.example\", \
             timeout=5)\n",
        );
        for contracts in ["high", "all"] {
            let init = ["init", "--yes", "--force", "--contracts", contracts];
            let (code, _, stderr) = p.heki(&init);
            assert_eq!(code, 0, "{stderr}");
            assert_eq!(concise(&p), (0, String::new()));
            let config = p.read("heki.toml");
            let scopes = format!("# scopes = [\"{package}.orders\", \"{package}.pricing\"]\n");
            assert!(config.contains(&scopes), "{config}");
            assert!(!config.contains("\n[[effect-boundaries]]"), "{config}");
        }
        // The keys it holds commented out, enabled, are a configuration `heki check` takes.
        let report = recommended(&p);
        let enabled = report["config_toml"].as_str().unwrap();
        assert!(enabled.contains("[[effect-boundaries]]"), "{enabled}");
        p.write("heki.toml", enabled);
        let (code, _, stderr) = p.heki(&["check"]);
        assert_eq!(code, 0, "{stderr}");
    }
}

#[test]
fn private_modules_nothing_crosses_are_a_wall() {
    assert_eq!(private(4).walls("walls_private_4"), []);
    let p = private(5).write("walls_private");
    let wall = recommended(&p)["import_walls"]["walls"][0].clone();
    assert_eq!(
        (&wall["form"], &wall["evidence"], &wall["modules"]),
        (&"private".into(), &5.into(), &7.into())
    );
    let config = enabled(&p);
    assert!(
        config.ends_with(
            "\n[[import-boundaries]]\nname = \"imports of private modules\"\n\
             forbid-imports = [\"<private>\"]\n\
             message = \"a private module (`_name`) is imported only inside its own package: \
             import the public name the package offers, or add one, or ask a maintainer to change \
             this contract\"\n"
        ),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    // Its own package and the tests go on importing it, and a new private module is covered.
    p.write("app/core/late.py", "import app.core._impl\n");
    p.write("tests/test_impl.py", "import app.core._impl\n");
    p.write("app/jobs/_queue.py", "");
    assert_eq!(concise(&p), (0, String::new()));
    p.write("app/cli/run.py", "import app.jobs._queue\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.starts_with("app/cli/run.py:1:8: IMP201 ") && stdout.lines().count() == 1,
        "{stdout}"
    );
    let (_, stdout, _) = private(5)
        .write("walls_private_text")
        .heki(&["recommend", "--all"]);
    assert!(
        stdout.contains(
            "\n  a private module (`_name`) is imported only inside its own package\n    judges 7 \
             module(s); 5 import(s) stay inside their package\n"
        ),
        "{stdout}"
    );
}

/// Most of what crosses such a wall is a name the project uses as a public one.
#[test]
fn a_crossed_private_wall_is_not_proposed() {
    let mut tree = private(50);
    tree.module("app.cli.run", &["app.core._impl".to_owned()]);
    let p = tree.write("walls_private_crossed");
    let walls = &recommended(&p)["import_walls"];
    assert_eq!(walls["walls"], serde_json::json!([]));
    assert_eq!(walls["rejected"], serde_json::json!([]));
    assert!(!enabled(&p).contains("import-boundaries"));
    // Code that is no part of the program crosses it too.
    let mut tree = private(5);
    tree.module("app.examples.e", &["app.core._impl".to_owned()]);
    assert_eq!(tree.walls("walls_private_sample"), []);
    // So does the import of a private module that the run leaves out, once it is there.
    let p = private(5).write("walls_private_left_out");
    p.write("app/core/__init__.py", "")
        .write("app/cli/run.py", "from app.core import _hidden\n")
        .write(".hekiignore", "_hidden.py\n");
    let cache = p.dir.join(".heki_cache");
    let recommend = ["recommend", "--output-format", "json"];
    let proposed = || {
        let ((_, out, err), _) = p.heki_incrementally(&cache, &recommend);
        let advice: serde_json::Value = serde_json::from_str(&out).expect(&err);
        advice["import_walls"]["walls"].as_array().unwrap().len()
    };
    assert_eq!(proposed(), 1);
    p.write("app/core/_hidden.py", "");
    assert_eq!(proposed(), 0);
    let (code, _, err) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(concise(&p), (0, String::new()));
    // The private modules of the top package are the whole project's.
    let mut tree = Tree::default();
    for name in names("app.p", 9) {
        tree.module(&format!("{name}.m"), &["app._shared".to_owned()]);
    }
    tree.module("app._shared", &[]);
    assert_eq!(tree.walls("walls_private_top"), []);
}

#[test]
fn program_code_never_imports_the_tests() {
    assert_eq!(tested("tests", 5, 2).walls("walls_tests_2"), []);
    assert_eq!(tested("tests", 4, 3).walls("walls_tests_small"), []);
    assert_eq!(tested("test", 5, 3).walls("walls_test"), clean("tests"));
    let p = tested("tests", 5, 3).write("walls_tests");
    let config = enabled(&p);
    assert!(
        config.ends_with(
            "\n[[import-boundaries]]\nname = \"imports of tests.*\"\nimporters = [\"app.*\"]\n\
             forbid-imports = [\"tests.*\"]\n\
             message = \"`app` never imports `tests.*`, its test code: move what both need out of \
             the tests, or ask a maintainer to change this contract\"\n"
        ),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
    p.write("tests/helpers.py", "");
    p.write("app/m1.py", "from tests import helpers\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.starts_with("app/m1.py:1:"), "{stdout}");
    // A program that uses its tests gets no wall, nor one with several packages at the top.
    let mut tree = tested("tests", 5, 3);
    tree.module("app.m1", &["tests.test_0".to_owned()]);
    assert_eq!(tree.walls("walls_tests_crossed"), []);
    let mut tree = tested("tests", 5, 3);
    for name in names("other.m", 5) {
        tree.module(&name, &[]);
    }
    assert_eq!(tree.walls("walls_tests_no_root"), []);
    let (_, stdout, _) = tested("tests", 5, 3)
        .write("walls_tests_text")
        .heki(&["recommend", "--all"]);
    assert!(
        stdout.contains("\n    judges 5 module(s); 3 test module(s) are outside it\n"),
        "{stdout}"
    );
}

#[test]
fn test_code_inside_the_package_is_no_crossing() {
    let excluded = |inside: &[&str], name: &str| {
        let mut tree = tested("tests", 5, 3);
        for module in inside {
            tree.module(module, &["tests.test_0".to_owned()]);
        }
        let report = recommended(&tree.write(name));
        let wall = report["import_walls"]["walls"][0].clone();
        assert_eq!(wall["form"], "tests", "{report}");
        wall["entry"]["exclude"].clone()
    };
    assert_eq!(
        excluded(&["app.conftest", "app.tests.test_a"], "walls_tests_inside"),
        serde_json::json!(["app.conftest", "app.tests.*"])
    );
    assert_eq!(
        excluded(
            &[
                "app.a.tests.test_a",
                "app.b.c.tests.test_b",
                "app.a.test.test_c"
            ],
            "walls_tests_nested"
        ),
        serde_json::json!(["app.a.test.*", "app.a.tests.*", "app.b.c.tests.*"])
    );
    // A wall names at most three of them, and leaves none out in silence.
    let more = |inside: &[&str], name: &str| {
        let mut tree = tested("tests", 5, 3);
        for module in inside {
            tree.module(module, &[]);
        }
        tree.walls(name)
    };
    let modules = ["app.test_0", "app.test_1", "app.test_2", "app.test_3"];
    assert_eq!(more(&modules[..3], "walls_tests_three"), clean("tests"));
    assert_eq!(more(&modules, "walls_tests_beside"), []);
    let packages = ["app.a.tests.t", "app.b.tests.t", "app.c.tests.t"];
    assert_eq!(
        more(
            &[&packages[..], &["app.conftest"]].concat(),
            "walls_tests_four"
        ),
        []
    );
}

/// `app/foo/test.py` is code of the program for heki: only a directory is named `test` for tests.
#[test]
fn a_tests_wall_excludes_no_module_of_the_program() {
    let with = |packages: &[&str], imports: &[String]| {
        let mut tree = tested("tests", 5, 3);
        tree.module("app.foo.test", imports);
        for package in packages {
            tree.module(&format!("{package}.test_a"), &["tests.test_0".to_owned()]);
        }
        tree
    };
    let one = ["app.bar.test"];
    let crossed = with(&one, &["tests.test_2".to_owned()]);
    let p = crossed.write("walls_test_module_crossed");
    assert_eq!(
        recommended(&p)["import_walls"]["walls"],
        serde_json::json!([])
    );
    assert!(!enabled(&p).contains("import-boundaries"));
    // Without the import the wall names the test package alone, so that a later import fails.
    let p = with(&one, &[]).write("walls_test_module");
    assert!(
        enabled(&p).contains("\nexclude = [\"app.bar.test.*\"]\n"),
        "{}",
        p.read("heki.toml")
    );
    p.write("app/foo/test.py", "import tests.test_2\n");
    let (code, stdout) = concise(&p);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.starts_with("app/foo/test.py:1:8: IMP201 "),
        "{stdout}"
    );
}

#[test]
fn at_most_three_walls_the_uncrossed_first() {
    // An entry layer one import crosses, file roles, private modules, and tests.
    let mut tree = entry(5, 30);
    tree.module("app.services.s0", &["app.api.r0".to_owned()]);
    for (name, (imports, functions)) in roles(20, 20).0 {
        let moved = |name: &str| name.replacen("app", "app.features", 1);
        let imports: Vec<String> = imports.iter().map(|i| moved(i)).collect();
        tree.module(&moved(&name), &imports)
            .functions(&moved(&name), functions);
    }
    let form = |form: &str, crossings: usize| (form.to_owned(), crossings);
    assert_eq!(tree.walls("walls_two"), [form("entry", 1), form("role", 0)]);
    for name in names("app.features.f0.a", 5) {
        tree.module(&name, &["app.features.f0._impl".to_owned()]);
    }
    tree.module("app.features.f0._impl", &[]);
    assert_eq!(
        tree.walls("walls_three"),
        [form("entry", 1), form("role", 0), form("private", 0)]
    );
    for name in names("tests.test_", 3) {
        tree.module(&name, &[]);
    }
    let three = [form("role", 0), form("private", 0), form("tests", 0)];
    assert_eq!(tree.walls("walls_four"), three);
    // With three walls there is no place for a state field.
    let p = tree.write("walls_three_and_a_field");
    let reader = "from app.job import Job\n\n\ndef show(job: Job) -> str:\n    return job.state\n";
    p.write(
        "app/job.py",
        "class Job:\n    def __init__(self) -> None:\n        self.state = \"\"\n\n\n\
         def close(job: Job) -> None:\n    job.state = \"closed\"\n",
    )
    .write("app/show.py", reader)
    .write("app/feed.py", reader);
    let config = enabled(&p);
    assert_eq!(
        config.matches("\n[[import-boundaries]]\n").count(),
        3,
        "{config}"
    );
    assert!(!config.contains("write-owners"), "{config}");
}

/// `backend/app` of relative imports, beside tests that name none of its modules: the names heki
/// gives the modules are of no import. Once a test imports `backend.app`, they are the code's.
#[test]
fn a_wall_whose_names_no_import_writes_is_written_commented_out() {
    let p = Project::new("walls_unconfirmed");
    p.write("backend/app/__init__.py", "");
    for i in 0..5 {
        p.write(&format!("backend/app/m{i}.py"), "from . import m0\n");
    }
    for i in 0..3 {
        p.write(&format!("tests/test_{i}.py"), "import os\n");
    }
    let config = enabled(&p);
    let table = "[[import-boundaries]]\nname = \"imports of tests.*\"\n\
                 importers = [\"backend.app.*\"]\n";
    assert!(
        config.contains(&format!(
            "\n# No import names these modules `backend.*`, so heki may not see an absolute import that crosses this wall. If the\n\
             # code runs from `backend/`, set `src = [\"backend\"]`, name the modules that way, and remove the `#`.\n\
             # {}",
            table.trim_end().replace('\n', "\n# ")
        )),
        "{config}"
    );
    let report = recommended(&p);
    let wall = &report["import_walls"]["walls"][0];
    assert_eq!(
        (&wall["form"], &wall["unconfirmed"]),
        (&"tests".into(), &"backend".into())
    );
    // The text says why, and only the block of `--all` has the table.
    let why = "    `heki init` does not enable it: no import writes the name of `backend/`, so heki \
               may not see an absolute import that crosses it\n";
    let (_, screen, _) = p.heki(&["recommend"]);
    let (_, all, _) = p.heki(&["recommend", "--all"]);
    assert!(screen.contains(why) && all.contains(why), "{screen}{all}");
    let declared = "[[import-boundaries]]";
    assert!(
        !screen.contains(declared) && all.contains(declared),
        "{screen}{all}"
    );
    // A module of the directory's name is no package that holds it.
    p.write("backend.py", "");
    let wall = &recommended(&p)["import_walls"]["walls"][0];
    assert_eq!(wall["unconfirmed"], "backend", "{wall}");
    std::fs::remove_file(p.dir.join("backend.py")).unwrap();
    p.write("tests/test_0.py", "from backend.app import *\n");
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let config = enabled(&p);
    assert!(config.contains(&format!("\n{table}")), "{config}");

    // Below a source root, the directory is named with it.
    let q = Project::new("walls_unconfirmed_below_src");
    q.write("heki.toml", "src = [\"src\"]\n")
        .write("src/acme/app/__init__.py", "");
    for i in 0..5 {
        q.write(&format!("src/acme/app/m{i}.py"), "from . import m0\n");
    }
    for i in 0..3 {
        q.write(&format!("tests/test_{i}.py"), "import os\n");
    }
    let wall = &recommended(&q)["import_walls"]["walls"][0];
    assert_eq!(wall["unconfirmed"], "src/acme", "{wall}");
}

/// The program that sets `Job.state` in `writers`, functions of `app.runner` or of `app.job`
/// itself, and reads it in two other modules.
fn job(name: &str, own: usize, foreign: usize, attribute: &str) -> Project {
    let p = Project::new(name);
    let step =
        |i: usize| format!("\n\ndef step{i}(job: Job) -> None:\n    job.{attribute} = \"{i}\"\n");
    let own: String = (0..own).map(step).collect();
    let foreign: String = (0..foreign).map(step).collect();
    let import = "from app.job import Job\n";
    let reader = format!("{import}\n\ndef show(job: Job) -> str:\n    return job.{attribute}\n");
    p.write("app/__init__.py", "")
        .write(
            "app/job.py",
            &format!(
                "class Job:\n    def __init__(self) -> None:\n        self.{attribute} = \"\"\n{own}"
            ),
        )
        .write("app/runner.py", &format!("{import}{foreign}"))
        .write("app/show.py", &reader)
        .write("app/feed.py", &reader);
    p
}

#[test]
fn high_enables_one_state_field() {
    let table = "\n[[write-owners]]\n";
    // Its own module writes it once, or another module in two functions.
    for (name, own, foreign, owner) in [
        ("state_field_own", 1, 0, "app.job"),
        ("state_field_foreign", 0, 2, "app.runner"),
    ] {
        let p = job(name, own, foreign, "state");
        let (code, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
        assert_eq!(code, 0, "{stderr}");
        let config = p.read("heki.toml");
        assert!(
            config.contains(table)
                && config.contains(&format!("allowed-writers = [\"{owner}\"]\n")),
            "{config}"
        );
        assert!(stderr.contains("(1 write-owners)"), "{stderr}");
        assert!(!stderr.contains("fine-grained"), "{stderr}");
        assert_eq!(concise(&p), (0, String::new()));
        p.write(
            "app/later.py",
            "from app.job import Job\n\n\ndef reset(job: Job) -> None:\n    job.state = \"\"\n",
        );
        let (code, stdout) = concise(&p);
        assert_eq!(code, 1, "{stdout}");
        assert!(stdout.starts_with("app/later.py:5:"), "{stdout}");
    }
    // A name only the constructor sets, one function of another module, or a private name is no
    // state of the project.
    for (name, foreign, attribute) in [
        ("state_field_constructed", 0, "state"),
        ("state_field_one_foreign", 1, "state"),
        ("state_field_private", 2, "_state"),
    ] {
        let p = job(name, 0, foreign, attribute);
        let (_, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
        assert!(!p.read("heki.toml").contains("write-owners"), "{stderr}");
        assert!(
            stderr.contains(
                "heki recommend found 1 fine-grained contract candidate(s): run `heki recommend --all` to inspect them.\n"
            ),
            "{stderr}"
        );
    }
    // The class changes `count`, which no other module reads, and never `state`, which two do.
    let p = job("state_field_beside_data", 0, 0, "state");
    p.write(
        "app/job.py",
        "class Job:\n    def __init__(self) -> None:\n        self.state = \"\"\n        \
         self.count = 0\n\n    def step(self) -> None:\n        self.count += 1\n",
    )
    .write(
        "app/tally.py",
        "from app.job import Job\n\n\ndef tally(job: Job) -> int:\n    return job.count\n",
    );
    let (_, _, stderr) = p.heki(&["init", "--yes", "--contracts", "high"]);
    assert!(!p.read("heki.toml").contains("write-owners"), "{stderr}");
    // Of two fields, the one more modules read; the other is counted.
    let p = job("state_field_two", 1, 0, "state");
    p.write(
        "app/cart.py",
        "class Cart:\n    def __init__(self) -> None:\n        self.total = 0\n\n\n\
         def add(cart: Cart) -> None:\n    cart.total += 1\n",
    );
    for name in ["a", "b", "c"] {
        p.write(
            &format!("app/{name}.py"),
            "from app.cart import Cart\n\n\ndef total(cart: Cart) -> int:\n    return cart.total\n",
        );
    }
    let config = enabled(&p);
    assert!(
        config.contains("targets = [\"app.cart.Cart.*\"]") && !config.contains("app.job"),
        "{config}"
    );
}

/// Each field of the enabled table is state by itself, and by what the program writes.
#[test]
fn a_state_field_is_judged_alone_and_by_the_program() {
    let written_by = |fields: &[&str]| {
        let options = "from app.options import Options\n";
        let p = job("state_field_beside_options", 0, 2, "state");
        let sets: String = (fields.iter())
            .map(|f| format!("\n\ndef set_{f}(o: Options) -> None:\n    o.{f} = 1\n"))
            .collect();
        p.write(
            "app/options.py",
            "class Options:\n    def __init__(self) -> None:\n        self.priority = 0\n        \
             self._seen = 0\n",
        )
        .write(
            "app/runner.py",
            &format!("{options}{}{sets}", p.read("app/runner.py")),
        );
        for name in ["show", "feed"] {
            let shows = "\n\ndef options(o: Options) -> int:\n    return o.priority + o._seen\n";
            let path = format!("app/{name}.py");
            p.write(&path, &format!("{options}{}{shows}", p.read(&path)));
        }
        p
    };
    // One function of another module sets `priority`, and `_seen` is private.
    let p = written_by(&["priority", "_seen"]);
    let config = enabled(&p);
    assert!(
        config
            .contains("\ntargets = [\"app.job.Job.state\"]\nallowed-writers = [\"app.runner\"]\n"),
        "{config}"
    );
    // The advice has the others in a table of their own.
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let report = recommended(&p);
    let targets: Vec<&serde_json::Value> = (report["contracts"].as_array().unwrap().iter())
        .map(|contract| &contract["entry"]["targets"])
        .collect();
    assert_eq!(
        targets,
        [
            &serde_json::json!(["app.options.Options._seen", "app.options.Options.priority"]),
            &serde_json::json!(["app.job.Job.state"])
        ],
        "{report}"
    );

    // Two fields of one class, only `state` set by two functions: no pattern of the class names
    // both, whichever comes first.
    for other in ["priority", "zone"] {
        let p = job("state_field_of_one_class", 0, 2, "state");
        let both = p
            .read("app/job.py")
            .replace("self.state", &format!("self.{other} = self.state"));
        let sets = format!("\n\ndef choose(job: Job) -> None:\n    job.{other} = \"x\"\n");
        p.write("app/job.py", &both).write(
            "app/runner.py",
            &format!("{}{sets}", p.read("app/runner.py")),
        );
        for name in ["app/show.py", "app/feed.py"] {
            let reads = p
                .read(name)
                .replace("job.state", &format!("job.state + job.{other}"));
            p.write(name, &reads);
        }
        let config = enabled(&p);
        assert!(
            config.contains("\ntargets = [\"app.job.Job.state\"]\n") && !config.contains(other),
            "{config}"
        );
    }

    // Only the methods of a test set `state` after the constructor.
    let p = job("state_field_of_a_fake", 0, 0, "state");
    p.write(
        "tests/test_job.py",
        "from app.job import Job\n\n\nclass Fake(Job):\n    def on(self) -> None:\n        \
         self.state = \"on\"\n\n    def off(self) -> None:\n        self.state = \"off\"\n",
    );
    let config = enabled(&p);
    assert!(!config.contains("write-owners"), "{config}");
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let evidence = &recommended(&p)["contracts"][0]["evidence"];
    assert_eq!(evidence["functions"]["count"], 0, "{evidence}");
}

/// A wall that a file leaves by its new name needs `src` as one that a file enters by it does.
#[test]
fn a_wall_that_holds_without_a_renamed_module_is_enabled_with_its_source_root() {
    let p = tested("tests", 6, 3).write("walls_renamed_out_of_scope");
    p.write("app/extra/helper.py", "")
        .write("app/extra/use.py", "import helper\nimport tests.test_0\n");
    let config = enabled(&p);
    assert!(
        config.contains("\nsrc = [\"app/extra\"]\n")
            && config.contains("\nforbid-imports = [\"tests.*\"]\n"),
        "{config}"
    );
    assert_eq!(concise(&p), (0, String::new()));
}

/// A wall drawn from part of the project may be crossed in the rest, which the screen says.
#[test]
fn the_screen_says_when_the_walls_hold_for_part_of_the_project() {
    let mut tree = Tree::default();
    tree.module("app.core._impl", &[]);
    for name in names("app.core.m", 5) {
        tree.module(&name, &["app.core._impl".to_owned()]);
    }
    tree.module("app.web.admin", &["app.core._impl".to_owned()]);
    tree.module("app.cli.main", &[]);
    let p = tree.write("walls_part");
    let (code, screen, stderr) = p.heki(&["recommend", "app/core", "app/cli"]);
    assert_eq!(code, 0, "{stderr}");
    let (note, rest) = screen.split_once("\n\nRules to turn on\n").unwrap();
    assert!(
        note.lines().nth(1).unwrap().starts_with("  Note: ")
            && note.contains(" below the project root were not analyzed (")
            && note.contains("app/web/admin.py")
            && note
                .ends_with("), so the walls and the parameters hold for the analyzed files only"),
        "{screen}"
    );
    assert!(rest.contains("[[tool.heki.import-boundaries]]"), "{screen}");
    let (_, whole, _) = p.heki(&["recommend"]);
    assert!(
        !whole.contains("Note: ") && !whole.contains("import-boundaries"),
        "{whole}"
    );
}

/// The rows `text` takes on a terminal of 100 columns.
fn rows(text: &str) -> usize {
    (text.lines())
        .map(|line| line.chars().count().div_ceil(100).max(1))
        .sum()
}

#[test]
fn the_default_text_fits_a_screen() {
    // An entry layer one import crosses, file roles, and private modules, with more rules and
    // read-only parameters than the screen lists.
    let mut tree = entry(5, 30);
    tree.module("app.services.s0", &["app.api.r0".to_owned()]);
    for (name, (imports, functions)) in roles(20, 20).0 {
        let moved = |name: &str| name.replacen("app", "app.features", 1);
        let imports: Vec<String> = imports.iter().map(|i| moved(i)).collect();
        tree.module(&moved(&name), &imports)
            .functions(&moved(&name), functions);
    }
    for name in names("app.features.f0.a", 5) {
        tree.module(&name, &["app.features.f0._impl".to_owned()]);
    }
    tree.module("app.features.f0._impl", &[]);
    let p = tree.write("walls_screen");
    p.write("app/stores/rules.py", RULES);
    let sums: String = (0..20)
        .map(|i| format!("def sum{i}(rows: list[int]) -> int:\n    return sum(rows)\n\n\n"))
        .collect();
    p.write("app/stores/sums.py", &sums);
    let report = recommended(&p);
    let screen = report["content"].as_str().unwrap();
    let count = |start: &str, end: &str| {
        let lines = screen.lines().map(str::trim_start);
        lines
            .filter(|l| l.starts_with(start) && l.contains(end))
            .count()
    };
    assert_eq!(count("", " exact  "), 5, "{screen}");
    assert_eq!(count("app/stores/sums.py:", " -> Sequence[int]"), 3);
    assert!(
        screen.contains("\n  20 group(s) of parameters "),
        "{screen}"
    );
    let walls = report["import_walls"]["walls"].as_array().unwrap();
    assert_eq!(walls.len(), 3);
    for wall in walls {
        assert_eq!(count(wall["keeps"].as_str().unwrap(), ""), 1, "{screen}");
    }
    assert!(rows(screen) <= 45, "{} rows: {screen}", rows(screen));

    let sample = Project::new("walls_screen_sample");
    for file in ["api", "models", "report", "store"] {
        let path = format!("app/{file}.py");
        sample.write(&path, &repo_file(&format!("tests/sample_service/{path}")));
    }
    sample.write(
        "pyproject.toml",
        &repo_file("tests/sample_service/pyproject.toml"),
    );
    let report = recommended(&sample);
    let screen = report["content"].as_str().unwrap();
    assert!(rows(screen) <= 45, "{} rows: {screen}", rows(screen));
}
