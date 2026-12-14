//! The code of a class body end to end through the real binary: a class attribute's value, a
//! method's decorator, and its default arguments run when the class statement runs, so the
//! contracts judge them as the class for a class statement the module body runs (a nested class by
//! its own qualname), and in the function running it for a class in a function. A method's own body is no class body.

mod common;

use common::Project;
use serde_json::Value;

/// `(path, line, column, rule, qualname)` of every diagnostic of `heki check`.
fn found(p: &Project) -> Vec<(String, u64, u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "src"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn d(
    path: &str,
    line: u64,
    column: u64,
    rule: &str,
    qualname: &str,
) -> (String, u64, u64, String, String) {
    (path.into(), line, column, rule.into(), qualname.into())
}

const FACTS: &str = r#"class FinalFacts:
    def __init__(self, modules: tuple[str, ...]) -> None:
        self.modules = modules


def seal(modules: tuple[str, ...]) -> FinalFacts:
    return FinalFacts(modules)
"#;

const BODY: &str = r#"from pkg.facts import FinalFacts


def decorate(value: object) -> object:
    return lambda function: function


class Pass:
    held = FinalFacts(())

    @decorate(FinalFacts(()))
    def seal(self, facts: FinalFacts = FinalFacts(())) -> None:
        pass


@decorate(FinalFacts(()))
def module_level(facts: FinalFacts = FinalFacts(())) -> None:
    pass
"#;

fn final_facts(name: &str, allowed: &str, body: &str) -> Project {
    let p = Project::new(name);
    p.write("src/pkg/__init__.py", "")
        .write("src/pkg/facts.py", FACTS)
        .write("src/pkg/body.py", body)
        .write(
            "heki.toml",
            &format!(
                r#"[[call-owners]]
name = "final-facts"
targets = ["pkg.facts.FinalFacts"]
allowed-callers = {allowed}
references = "all"
attribution = "lexical"
"#
            ),
        );
    p
}

#[test]
fn class_body_calls_are_judged_as_the_class() {
    let p = final_facts(
        "class_bodies_module",
        r#"["pkg.facts.seal", "pkg.facts.seal.*"]"#,
        BODY,
    );
    assert_eq!(
        found(&p),
        vec![
            d("src/pkg/body.py", 9, 12, "MUT204", "Pass"),
            d("src/pkg/body.py", 11, 15, "MUT204", "Pass"),
            d("src/pkg/body.py", 12, 40, "MUT204", "Pass"),
            d("src/pkg/body.py", 16, 11, "MUT204", "<module>"),
            d("src/pkg/body.py", 17, 38, "MUT204", "<module>"),
        ]
    );
}

/// A class statement the module body runs is judged as its class (a nested class by its own
/// qualname), so the module body allowed does not allow it. A class in an allowed function, and
/// the methods of that class, are that function's nested code. A method's body is the method's.
#[test]
fn class_body_calls_follow_the_code_running_the_class_statement() {
    let allowed_module = final_facts(
        "class_bodies_allowed_module",
        r#"["pkg.body.<module>", "pkg.body.Pass", "pkg.body.Pass.Inner", "pkg.facts.seal"]"#,
        &BODY.replace(
            "    held = FinalFacts(())\n",
            "    held = FinalFacts(())\n\n    class Inner:\n        kept = FinalFacts(())\n",
        ),
    );
    assert_eq!(found(&allowed_module), vec![]);

    let in_function = final_facts(
        "class_bodies_in_function",
        r#"["pkg.body.build", "pkg.facts.seal"]"#,
        r#"from pkg.facts import FinalFacts


def build() -> object:
    class Local:
        held = FinalFacts(())

        def make(self) -> FinalFacts:
            return FinalFacts(())

    return Local


class Pass:
    def make(self) -> FinalFacts:
        return FinalFacts(())
"#,
    );
    assert_eq!(
        found(&in_function),
        vec![d("src/pkg/body.py", 16, 16, "MUT204", "Pass.make")]
    );
}

/// A class made under a `global` declaration in another class body is run by the module body,
/// as both class statements are: the maker is no function, so the code is the class's own.
#[test]
fn a_class_made_by_a_class_body_is_judged_as_itself() {
    let source = r#"from pkg.facts import FinalFacts


class Outer:
    global Inner

    class Inner:
        held = FinalFacts(())
"#;
    let allowed_class = final_facts(
        "class_bodies_global_in_class",
        r#"["pkg.body.Inner", "pkg.facts.seal"]"#,
        source,
    );
    assert_eq!(found(&allowed_class), vec![]);

    let allowed_maker = final_facts(
        "class_bodies_global_in_class_maker",
        r#"["pkg.body.Outer", "pkg.facts.seal"]"#,
        source,
    );
    assert_eq!(
        found(&allowed_maker),
        vec![d("src/pkg/body.py", 8, 16, "MUT204", "Inner")]
    );
}

/// A class made under a `global` declaration in a class body that a function makes runs once per
/// call of that function, as the maker does: its code, in a lambda too, is the function's.
#[test]
fn a_class_made_by_a_class_body_a_function_makes_is_judged_in_the_function() {
    let source = r#"from pkg.facts import FinalFacts


def make() -> None:
    global Outer

    class Outer:
        global Inner

        class Inner:
            held = FinalFacts(())
            kept = (lambda: FinalFacts(()))()


make()
"#;
    let allowed_function = final_facts(
        "class_bodies_global_in_made_class",
        r#"["pkg.body.make", "pkg.facts.seal"]"#,
        source,
    );
    assert_eq!(found(&allowed_function), vec![]);

    let allowed_class = final_facts(
        "class_bodies_global_in_made_class_inner",
        r#"["pkg.body.Inner", "pkg.body.Outer", "pkg.facts.seal"]"#,
        source,
    );
    assert_eq!(
        found(&allowed_class),
        vec![
            d("src/pkg/body.py", 11, 20, "MUT204", "make"),
            d("src/pkg/body.py", 12, 29, "MUT204", "make"),
        ]
    );
}

/// What a class body at module level reads, writes, and reaches is the class's, for the effect
/// boundaries too.
#[test]
fn class_body_reads_writes_and_effects_are_the_class() {
    let p = Project::new("class_bodies_other_contracts");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/store.py",
            r#"class Store:
    limit: int = 3
    owner: str = ""


STORE = Store()


def load() -> int:
    return 1
"#,
        )
        .write(
            "src/pkg/body.py",
            r#"from pkg.store import STORE, Store, load


class Settings:
    limit = Store.limit
    STORE.owner = "settings"
    loaded = load()
"#,
        )
        .write(
            "heki.toml",
            r#"[[read-owners]]
name = "limit"
targets = ["pkg.store.Store.limit"]
allowed-readers = ["pkg.store"]
attribution = "lexical"

[[write-owners]]
name = "owner"
targets = ["pkg.store.Store.owner"]
allowed-writers = ["pkg.store"]
attribution = "lexical"

[[effect-boundaries]]
name = "no-load"
scopes = ["pkg.body.Settings"]
forbid-calls = ["pkg.store.load"]
"#,
        );
    assert_eq!(
        found(&p),
        vec![
            d("src/pkg/body.py", 5, 13, "MUT203", "Settings"),
            d("src/pkg/body.py", 6, 5, "MUT201", "Settings"),
            d("src/pkg/body.py", 7, 14, "EFF201", "Settings"),
        ]
    );
}

/// A write in a class body at module level is the class's: the write of a target outside its
/// writers is reported under the class, and one of an attribute no target names is not.
#[test]
fn a_class_body_write_of_a_target_is_the_class() {
    let p = Project::new("class_bodies_target_write");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/store.py",
            r#"class Store:
    def __init__(self) -> None:
        self.owner = ""


class Cache:
    def __init__(self) -> None:
        self.size = 0


STORE = Store()
CACHE = Cache()
"#,
        )
        .write(
            "src/pkg/body.py",
            r#"from pkg.store import CACHE, STORE


class Settings:
    STORE.alias = "settings"
    CACHE.extra = 1
"#,
        )
        .write(
            "heki.toml",
            r#"[[write-owners]]
name = "state"
targets = ["pkg.store.Store.owner", "pkg.store.Store.alias", "pkg.store.Cache.size"]
allowed-writers = ["pkg.store"]
"#,
        );
    assert_eq!(
        found(&p),
        vec![d("src/pkg/body.py", 5, 5, "MUT201", "Settings")]
    );
}

/// A class body reads a name it binds later, or one after its `del`, from the module's globals,
/// never from an enclosing function's variable of the same name: an effect boundary's read entry
/// of the module's own global names the read, at module level and in a function whose parameter
/// has the same name.
#[test]
fn a_class_body_read_before_its_own_binding_reads_the_module_global() {
    let p = Project::new("class_bodies_later_global_reads");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/before.py",
            "SECRET = \"x\"\n\n\nclass Before:\n    a = SECRET\n    SECRET = 42\n",
        )
        .write(
            "src/pkg/inner.py",
            "SECRET = \"x\"\n\n\ndef make(SECRET):\n    class Inner:\n        a = SECRET\n        SECRET = 42\n\n    return Inner\n",
        )
        .write(
            "src/pkg/deleted.py",
            "SECRET = \"x\"\n\n\nclass Deleted:\n    SECRET = 1\n    del SECRET\n    a = SECRET\n",
        )
        .write(
            "heki.toml",
            r#"[[effect-boundaries]]
name = "gate"
scopes = ["pkg.before.Before", "pkg.inner.make", "pkg.deleted.Deleted"]
forbid-reads = [{ modules = ["pkg.*"], names = ["SECRET"] }]
"#,
        );
    assert_eq!(
        found(&p),
        vec![
            d("src/pkg/before.py", 5, 9, "EFF201", "Before"),
            d("src/pkg/deleted.py", 6, 9, "EFF201", "Deleted"),
            d("src/pkg/inner.py", 6, 13, "EFF201", "make"),
        ]
    );
}

/// The object a class body reads from the module's globals before its own binding of the name,
/// or after its `del`, is the global's: changing it in place changes the module global, never
/// the enclosing function's parameter of the same name.
#[test]
fn a_class_body_change_of_a_name_it_binds_later_changes_the_module_global() {
    let p = Project::new("class_bodies_later_global_changes");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write(
            "pkg/registry.py",
            r#"REGISTRY = []


class Before:
    REGISTRY.append(1)
    REGISTRY = []


def make(REGISTRY):
    class Inner:
        REGISTRY.append(1)
        REGISTRY = []

    return Inner


def deleted():
    class Deleted:
        REGISTRY = []
        del REGISTRY
        REGISTRY.append(1)

    return Deleted
"#,
        );
    let changed = |symbol: &str| -> Vec<(String, u64)> {
        let (code, stdout, stderr) = p.heki(&["inspect", symbol, "--output-format", "json"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let inspected: Value = serde_json::from_str(&stdout).unwrap();
        (inspected["changes"]["globals"].as_array().unwrap().iter())
            .map(|g| {
                let name = g["name"].as_str().unwrap().to_owned();
                (name, g["at"]["line"].as_u64().unwrap())
            })
            .collect()
    };
    assert_eq!(changed("pkg/registry.py:5"), [("REGISTRY".to_owned(), 5)]);
    assert_eq!(changed("pkg.registry.make"), [("REGISTRY".to_owned(), 11)]);
    assert_eq!(
        changed("pkg.registry.deleted"),
        [("REGISTRY".to_owned(), 21)]
    );
}

/// Whose object a class body changes: a name it never binds is the function's variable around
/// it (past any class body between them, as a class nested in another class skips the outer
/// one), a name it binds later is the module global (also through `+=`, which reads it first),
/// and a method's `nonlocal` name beside zero-argument `super()` is the function's variable,
/// never the class attribute of the same name.
#[test]
fn a_class_body_changes_the_object_of_the_scope_it_reads_the_name_from() {
    let p = Project::new("class_bodies_change_scopes");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write(
            "pkg/registry.py",
            r#"REGISTRY = []


class Base:
    def method(self):
        return 0


def free(REGISTRY):
    class Free:
        REGISTRY.append(1)

    return Free


def nested(REGISTRY):
    class Outer:
        REGISTRY = ()

        class Inner:
            REGISTRY.append(1)

    return Outer


def augmented(REGISTRY):
    class Inner:
        REGISTRY += [1]

    return Inner


def beside_super(REGISTRY):
    class Child(Base):
        REGISTRY = ()

        def method(self):
            nonlocal REGISTRY
            REGISTRY.append(1)
            return super().method()

    return Child
"#,
        );
    let changed = |symbol: &str| -> Vec<(String, Option<String>, u64)> {
        let (code, stdout, stderr) = p.heki(&["inspect", symbol, "--output-format", "json"]);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        let inspected: Value = serde_json::from_str(&stdout).unwrap();
        (inspected["changes"]["globals"].as_array().unwrap().iter())
            .map(|g| {
                let name = g["name"].as_str().unwrap().to_owned();
                let cell_of = g["cell_of"].as_str().map(str::to_owned);
                (name, cell_of, g["at"]["line"].as_u64().unwrap())
            })
            .collect()
    };
    let cell = |function: &str, line| {
        let of = format!("pkg.registry.{function}");
        vec![("REGISTRY".to_owned(), Some(of), line)]
    };
    assert_eq!(changed("pkg.registry.free"), cell("free", 11));
    assert_eq!(changed("pkg.registry.nested"), cell("nested", 21));
    assert_eq!(
        changed("pkg.registry.augmented"),
        [("REGISTRY".to_owned(), None, 28)]
    );
    assert_eq!(changed("pkg/registry.py:39"), cell("beside_super", 39));
    let (code, stdout, stderr) =
        p.heki(&["inspect", "pkg/registry.py:39", "--output-format", "json"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    let inspected: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(inspected["callees"][0]["fqn"], "pkg.registry.Base.method");
}

/// `(line, rule)` of each report of `rules` on `app.py` holding `source`.
fn rules_on(name: &str, rules: &str, source: &str) -> Vec<(u64, String)> {
    let p = Project::new(name);
    p.write("app.py", source);
    let (code, stdout, stderr) = p.check(&["--select", rules, "--output-format", "json", "."]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const WAITS: &str = r#"import time

_IS_SYNC = False


def blocking() -> None:
    time.sleep(1)


def parse(text: str) -> int:
    return int(text)


def on_some_paths(flag: bool) -> None:
    if flag:
        class Held:
            value = blocking()


def always() -> None:
    class Held:
        value = blocking()


def caught(text: str) -> None:
    try:
        class Held:
            parsed = parse(text)
            value = blocking()
    except ValueError:
        pass


def in_finally(text: str) -> None:
    try:
        parse(text)
    finally:
        class Held:
            value = blocking()


def nested(flag: bool) -> None:
    class Outer:
        if flag:
            class Inner:
                value = blocking()


def nested_always() -> None:
    class Outer:
        class Inner:
            value = blocking()


async def handle(flag: bool, text: str) -> None:
    on_some_paths(flag)
    always()
    caught(text)
    in_finally(text)
    nested(flag)
    nested_always()


async def handle_never() -> None:
    if _IS_SYNC:
        class Held:
            value = blocking()


async def handle_branch(flag: bool) -> None:
    if flag:
        class Held:
            value = blocking()
"#;

/// A function has made a call of a class body whenever it returns only when it has run the
/// `class` statement to its end whenever it returns: not behind a branch, not where the body may
/// raise into a handler that goes on, and for a nested class, the statements around it too. A
/// class statement in a `finally` body runs on the way out of the `try`, and one no path
/// reaches never runs its body: its call is not reported.
#[test]
fn a_class_body_call_runs_on_every_return_only_with_its_class_statement() {
    assert_eq!(
        rules_on("class_bodies_every_return", "EFF101", WAITS),
        vec![
            (56, "EFF101 [heuristic]".to_owned()),
            (57, "EFF101".to_owned()),
            (58, "EFF101 [heuristic]".to_owned()),
            (59, "EFF101".to_owned()),
            (60, "EFF101 [heuristic]".to_owned()),
            (61, "EFF101".to_owned()),
            // The reported call is the class body's own: it waits whenever it returns.
            (73, "EFF101".to_owned()),
        ]
    );
}

/// The same holds along an `EFF103` chain: a helper that runs the query in a class body behind
/// a branch does not send it on every iteration.
#[test]
fn a_query_in_a_class_body_behind_a_branch_is_not_sent_on_every_iteration() {
    let open = r#"import sqlite3

SQL = "SELECT * FROM t WHERE id = ?"


def fetch(db: sqlite3.Cursor, x: str) -> None:
    db.execute(SQL, (x,))


def query(db: sqlite3.Cursor, x: str, flag: bool) -> None:
    if flag:
        class Row:
            value = fetch(db, x)


def process(db: sqlite3.Cursor, items: list[str], flag: bool) -> None:
    for x in items:
        query(db, x, flag)
"#;
    assert_eq!(
        rules_on("class_bodies_query_branch", "EFF103", open),
        vec![(18, "EFF103 [heuristic]".to_owned())]
    );
    let closed = open.replace(
        "    if flag:\n        class Row:\n            value = fetch(db, x)\n",
        "    class Row:\n        value = fetch(db, x)\n",
    );
    assert_eq!(
        rules_on("class_bodies_query_always", "EFF103", &closed),
        vec![(17, "EFF103".to_owned())]
    );
}

/// At module level, a class statement behind a branch, a nested one included, is still the code
/// of its class: a scope naming the class checks its body and the nested class's, each under its
/// own name, and the module body leaves them out.
#[test]
fn a_class_body_behind_a_branch_at_module_level_is_the_class() {
    let p = Project::new("class_bodies_module_branch");
    p.write("src/pkg/__init__.py", "")
        .write("src/pkg/store.py", "def load() -> int:\n    return 1\n")
        .write(
            "src/pkg/body.py",
            r#"import os

from pkg.store import load

if os.environ.get("SETTINGS"):
    class Settings:
        loaded = load()

        class Inner:
            again = load()
"#,
        )
        .write(
            "heki.toml",
            r#"[[effect-boundaries]]
name = "no-load"
scopes = ["pkg.body.Settings"]
forbid-calls = ["pkg.store.load"]
"#,
        );
    assert_eq!(
        found(&p),
        vec![
            d("src/pkg/body.py", 7, 18, "EFF201", "Settings"),
            d("src/pkg/body.py", 10, 21, "EFF201", "Settings.Inner"),
        ]
    );
    p.write(
        "heki.toml",
        "[[effect-boundaries]]\nname = \"no-load\"\nscopes = [\"pkg.body.<module>\"]\nforbid-calls = [\"pkg.store.load\"]\n",
    );
    assert_eq!(found(&p), []);
}

/// `heki.toml` of an effect boundary `env` over `scope` forbidding environment reads, which
/// reports what it cannot judge.
fn environment_boundary(scope: &str) -> String {
    format!(
        "[[effect-boundaries]]\nname = \"env\"\nscopes = [\"{scope}\"]\nforbid = [\"reads-environment\"]\nunresolved = \"report\"\n"
    )
}

/// A class and a function of one name, each defined in one branch of an `if`, are two scopes
/// the entry naming them holds: the function is searched beside the class.
#[test]
fn a_class_and_a_function_of_one_name_are_each_a_scope() {
    let p = Project::new("class_bodies_name_shared_with_function");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/build.py",
            r#"import os

if os.environ.get("NEW"):
    class Build:
        pass
else:
    def Build():
        return os.getenv("MODE")
"#,
        )
        .write("heki.toml", &environment_boundary("pkg.build.Build"));
    assert_eq!(
        found(&p),
        vec![d("src/pkg/build.py", 8, 16, "EFF201", "Build")]
    );
}

/// A class body past its IR budget is one call of an unknown callable at the whole class
/// statement, which starts before the class's name: that call is still the class's code,
/// reported under the class and left out of the module body.
#[test]
fn a_class_body_heki_does_not_model_is_the_class() {
    let mut lines = vec![
        "import os".to_owned(),
        String::new(),
        String::new(),
        "class Huge:".to_owned(),
        "    for x in range(3):".to_owned(),
    ];
    // Each `finally` body is copied once per way out of its `try`, past the budget.
    let mut pad = "        ".to_owned();
    for i in 0..14 {
        lines.extend([
            format!("{pad}try:"),
            format!("{pad}    if x:"),
            format!("{pad}        break"),
            format!("{pad}    g{i}(x)"),
            format!("{pad}finally:"),
        ]);
        pad.push_str("    ");
    }
    lines.extend([
        format!("{pad}os.getenv(\"MODE\")"),
        String::new(),
        String::new(),
        "TOP = missing()".to_owned(),
    ]);
    let top = lines.len() as u64;
    let p = Project::new("class_bodies_unmodeled");
    p.write("src/pkg/__init__.py", "")
        .write("src/pkg/body.py", &(lines.join("\n") + "\n"))
        .write("heki.toml", &environment_boundary("pkg.body.Huge"));
    assert_eq!(
        found(&p),
        vec![d("src/pkg/body.py", 4, 1, "EFF201", "Huge")]
    );
    p.write("heki.toml", &environment_boundary("pkg.body.<module>"));
    assert_eq!(
        found(&p),
        vec![d("src/pkg/body.py", top, 7, "EFF201", "<module>")]
    );
}

/// A frame read the module body runs outside every class statement is the module body's own: a
/// boundary over the module reports a body heki does not model, one over a class the module runs
/// does not. A class a function makes is the function's code, so a frame read in its body is
/// neither the module's nor a class's the module runs.
#[test]
fn what_heki_does_not_model_in_a_module_is_the_part_holding_it() {
    let source = r#"import os


class Build:
    pass


def make():
    class Local:
        snapshot = locals()

    return Local
"#;
    let p = Project::new("class_bodies_unmodeled_part");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/build.py",
            &format!("{source}\n\nSNAPSHOT = vars()\n"),
        )
        .write("heki.toml", &environment_boundary("pkg.build.<module>"));
    assert_eq!(
        found(&p),
        vec![d("src/pkg/build.py", 1, 1, "EFF201", "<module>")]
    );
    p.write("heki.toml", &environment_boundary("pkg.build.Build"));
    assert_eq!(found(&p), []);
    p.write("src/pkg/build.py", source)
        .write("heki.toml", &environment_boundary("pkg.build.<module>"));
    assert_eq!(found(&p), []);
}

/// What a class body reaches, and what a boundary cannot judge there, is named with the class:
/// the call of each related location, and the function holding each site the report lists.
#[test]
fn what_a_class_body_reaches_is_named_with_the_class() {
    let p = Project::new("class_bodies_named_reach");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/build.py",
            r#"import os


def helper():
    return os.getenv("MODE")


class Build:
    result = missing()
    mode = helper()
"#,
        )
        .write("heki.toml", &environment_boundary("pkg.build.Build"));
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "src"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let texts = |d: &Value, list: &str, field: &str| -> Vec<String> {
        (d[list].as_array().into_iter().flatten())
            .map(|v| v[field].as_str().unwrap().to_owned())
            .collect()
    };
    let named: Vec<(u64, Vec<String>, Vec<String>)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                texts(d, "related", "message"),
                texts(d, "unresolved_sites", "function"),
            )
        })
        .collect();
    assert_eq!(
        named,
        [
            (
                9,
                vec!["`Build` calls `missing`".to_owned()],
                vec!["pkg.build.Build".to_owned()]
            ),
            (
                10,
                vec![
                    "`Build` calls `pkg.build.helper`".to_owned(),
                    "`helper` calls `os.getenv`".to_owned()
                ],
                Vec::new()
            ),
        ]
    );
}

/// A class only a project stub declares, next to an implementation without it: the declarations
/// of the module are the implementation's, so the code of the class body is judged in the
/// class's own name, and each report is in the stub, at the access.
#[test]
fn a_class_only_the_stub_declares_is_reported_in_the_stub() {
    let p = Project::new("class_bodies_stub_only_class");
    p.write("src/pkg/__init__.py", "")
        .write(
            "src/pkg/model.py",
            r#"class Model:
    fields: int = 0


def guarded() -> None:
    pass
"#,
        )
        .write(
            "src/pkg/consumer.py",
            r#"def present() -> int:
    return 1
"#,
        )
        .write(
            "src/pkg/consumer.pyi",
            r#"from pkg.model import Model, guarded


class StubOnly:
    read = lambda: Model().fields
    run = lambda: guarded()
    peek = lambda name: getattr(Model(), name)

def present() -> int: ...
"#,
        )
        .write(
            "heki.toml",
            r#"[[read-owners]]
name = "fields"
targets = ["pkg.model.Model.fields"]
allowed-readers = ["pkg.model"]
attribution = "lexical"
unresolved = "report"

[[call-owners]]
name = "guarded"
targets = ["pkg.model.guarded"]
allowed-callers = ["pkg.model"]
attribution = "lexical"
"#,
        );
    assert_eq!(
        found(&p),
        vec![d("src/pkg/consumer.pyi", 5, 20, "MUT206", "StubOnly")]
    );
}
