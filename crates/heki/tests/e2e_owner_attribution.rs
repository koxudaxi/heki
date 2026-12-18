//! `attribution` and `own-receiver` on `write-owners`, `read-owners`, and `call-owners`, end to
//! end through the real binary. By default (`"call-graph"`) a private helper hands its accesses
//! to its callers and a function that only runs inside allowed functions is allowed; with
//! `"lexical"` an access is judged in the function whose code holds it, a lambda, comprehension,
//! or generator expression being part of the function it is written in. With `own-receiver =
//! "allow"`, an access through the receiver of the method it is judged in is allowed.

mod common;

use common::Project;
use serde_json::Value;

/// `(path, line, column, code, message)` of every report of `p`, sorted.
fn reports(p: &Project) -> Vec<(String, u64, u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, u64, u64, String, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().replace('\\', "/"),
                d["line"].as_u64().unwrap(),
                d["column"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn report(
    path: &str,
    line: u64,
    column: u64,
    code: &str,
    message: &str,
) -> (String, u64, u64, String, String) {
    (
        path.to_owned(),
        line,
        column,
        code.to_owned(),
        message.to_owned(),
    )
}

const DECIDE_CORE: &str = "def decide() -> int:\n    return 1\n\n\nclass Base:\n    pass\n";

const DECIDE_SITE: &str = r#"from pkg.core import Base, decide


def adapter() -> int:
    return public_helper() + _private_helper()


def public_helper() -> int:
    return decide()


def _private_helper() -> int:
    return decide()


class Derived(Base):
    pass
"#;

#[test]
fn a_lexical_contract_judges_the_function_holding_the_call() {
    let run = |keys: &str| {
        let p = Project::new(&format!("attribution_decide_{}", keys.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.decide\", \"pkg.core.Base\"]\nallowed-callers = [\"pkg.core\", \"pkg.site.adapter\"]\nsubclasses = false\n{keys}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", DECIDE_CORE)
        .write("pkg/site.py", DECIDE_SITE);
        reports(&p)
    };
    let helper = |line: u64, func: &str| {
        report(
            "pkg/site.py",
            line,
            12,
            "MUT204",
            &format!("`{func}` calls `pkg.core.decide` outside the call owners of `home`"),
        )
    };
    let base = report(
        "pkg/site.py",
        16,
        1,
        "MUT204",
        "`<module>` subclasses `pkg.core.Base` outside the call owners of `home`",
    );
    // Both helpers only run inside the allowed `adapter`, and the class base is no reference.
    assert_eq!(run("references = \"calls\"\n"), vec![]);
    assert_eq!(
        run("references = \"calls\"\nattribution = \"call-graph\"\n"),
        vec![]
    );
    assert_eq!(
        run("references = \"calls\"\nattribution = \"lexical\"\n"),
        vec![helper(9, "public_helper"), helper(13, "_private_helper")]
    );
    assert_eq!(
        run("references = \"calls-and-bases\"\n"),
        vec![base.clone()]
    );
    assert_eq!(
        run("references = \"calls-and-bases\"\nattribution = \"lexical\"\n"),
        vec![
            helper(9, "public_helper"),
            helper(13, "_private_helper"),
            base.clone()
        ]
    );
    // `"reads"` counts the bases too, and attributes them as the other references.
    assert_eq!(run("references = \"all\"\n"), vec![base.clone()]);
    assert_eq!(
        run("references = \"all\"\nattribution = \"lexical\"\n"),
        vec![
            helper(9, "public_helper"),
            helper(13, "_private_helper"),
            base
        ]
    );
}

const SCOPES: &str = r#"from pkg.core import decide


def adapter(xs: list[int]) -> int:
    total = sum(decide() for _ in xs)
    pick = lambda: decide()
    return total + pick()


def outer() -> int:
    def inner() -> int:
        return decide()

    return inner()


HANDLERS = [lambda: decide()]
"#;

const LAYER: &str = r#"from pkg.core import decide
from pkg.util import _relay


def entry() -> int:
    return _relay() + decide()
"#;

const UTIL: &str = r#"from pkg.core import decide


def _relay() -> int:
    return decide()
"#;

#[test]
fn a_lexical_contract_keeps_anonymous_scopes_with_their_function() {
    let run = |attribution: &str| {
        let p = Project::new(&format!("attribution_scopes_{}", attribution.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"home\"\ntargets = [\"pkg.core.decide\"]\nallowed-callers = [\"pkg.core\", \"pkg.site.adapter\"]\nforbidden-callers = [\"pkg.site.*\"]\n{attribution}\n[[tool.heki.call-owners]]\nname = \"layer\"\ntargets = [\"pkg.core.decide\"]\nforbidden-callers = [\"pkg.layer.*\"]\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/core.py", DECIDE_CORE)
        .write("pkg/site.py", SCOPES)
        .write("pkg/layer.py", LAYER)
        .write("pkg/util.py", UTIL);
        reports(&p)
    };
    let home = |line: u64, column: u64, func: &str| {
        report(
            "pkg/site.py",
            line,
            column,
            "MUT204",
            &format!("`{func}` calls `pkg.core.decide` inside the forbidden callers of `home`"),
        )
    };
    let layer = |line: u64, column: u64, message: &str| {
        report(
            "pkg/layer.py",
            line,
            column,
            "MUT204",
            &format!("{message} inside the forbidden callers of `layer`"),
        )
    };
    let direct = layer(6, 23, "`entry` calls `pkg.core.decide`");
    // The private `_relay` hands its call to the forbidden `entry`; the lambda nothing calls
    // keeps its call.
    assert_eq!(
        run(""),
        vec![
            layer(
                6,
                12,
                "`entry` calls `pkg.core.decide` via `pkg.util._relay`"
            ),
            direct.clone(),
            home(12, 16, "outer.<locals>.inner"),
            home(17, 21, "<module>.<locals>.<lambda>"),
        ]
    );
    // Judged lexically, `_relay` is no forbidden caller, and the generator expression and the
    // lambda are part of the allowed `adapter`, while a nested `def` is a function of its own and
    // a lambda of the module body is the module's.
    assert_eq!(
        run("attribution = \"lexical\"\n"),
        vec![
            direct,
            home(12, 16, "outer.<locals>.inner"),
            home(17, 21, "<module>"),
        ]
    );
}

const VAULT: &str = r#"class Vault:
    def __init__(self) -> None:
        self.secret = 1
        print(self.secret)
"#;

const PEEK: &str = r#"from pkg.vault import Vault


def _peek(v: Vault) -> int:
    return v.secret


def show(v: Vault) -> int:
    return v.secret


def guess(obj) -> int:
    return obj.secret
"#;

const STORE: &str = r#"from pkg.peek import _peek, guess, show
from pkg.vault import Vault


def store_read(v: Vault) -> int:
    return _peek(v) + show(v) + guess(v)
"#;

#[test]
fn a_lexical_read_contract_judges_the_function_holding_the_read() {
    let run = |attribution: &str| {
        let p = Project::new(&format!("attribution_reads_{}", attribution.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT206\"]\n\n[[tool.heki.read-owners]]\nname = \"vault\"\ntargets = [\"Vault.secret\"]\nallowed-readers = [\"pkg.store\"]\nunresolved = \"report\"\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/vault.py", VAULT)
        .write("pkg/peek.py", PEEK)
        .write("pkg/store.py", STORE);
        reports(&p)
    };
    // Every read runs inside the allowed `store_read`.
    assert_eq!(run(""), vec![]);
    // The initializer reading its own instance stays allowed; the parameter `guess` reads on is
    // an instance of a target class, which its allowed caller binds.
    assert_eq!(
        run("attribution = \"lexical\"\n"),
        vec![
            report(
                "pkg/peek.py",
                5,
                12,
                "MUT203",
                "`_peek` reads `Vault.secret` (by attribute) outside the read owners of `vault`"
            ),
            report(
                "pkg/peek.py",
                9,
                12,
                "MUT203",
                "`show` reads `Vault.secret` (by attribute) outside the read owners of `vault`"
            ),
            report(
                "pkg/peek.py",
                13,
                12,
                "MUT206",
                "`guess` reads `secret` (by attribute) on an object of unknown class outside the read owners of `vault`: heki cannot tell whether it reads `Vault.secret`"
            ),
        ]
    );
}

const MODEL: &str = r#"class Model:
    def __init__(self) -> None:
        self.fields: list[int] = []

    def seal(self) -> None:
        pass
"#;

const WRITERS: &str = r#"from pkg.model import Model


def _reset(m: Model) -> None:
    m.fields = []


def public_set(m: Model) -> None:
    m.fields = [1]


def fill(items: list[int]) -> None:
    items.append(1)


def touch(m: Model) -> None:
    fill(m.fields)


def _touch_privately(m: Model) -> None:
    fill(m.fields)


def call_seal(obj) -> None:
    obj.seal()
"#;

const WRITE_STORE: &str = r#"from pkg.model import Model
from pkg.writers import _reset, _touch_privately, call_seal, fill, public_set


def store_reset(m: Model) -> None:
    _reset(m)
    public_set(m)
    fill(m.fields)
    _touch_privately(m)
    call_seal(m)
"#;

#[test]
fn a_lexical_write_contract_judges_the_function_holding_the_write() {
    let run = |attribution: &str| {
        let p = Project::new(&format!("attribution_writes_{}", attribution.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT204\", \"MUT207\"]\n\n[[tool.heki.write-owners]]\nname = \"model\"\ntargets = [\"Model.fields\"]\nallowed-writers = [\"pkg.store\"]\n{attribution}\n[[tool.heki.call-owners]]\nname = \"seal\"\ntargets = [\"Model.seal\"]\nallowed-callers = [\"pkg.store\"]\nunresolved = \"report\"\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL)
        .write("pkg/writers.py", WRITERS)
        .write("pkg/store.py", WRITE_STORE);
        reports(&p)
    };
    let touch = report(
        "pkg/writers.py",
        17,
        5,
        "MUT201",
        "`touch` writes `Model.fields` (through a helper) via `pkg.writers.fill` outside the write owners of `model`",
    );
    // `touch` hands the field to a helper that changes it, and nothing calls it.
    assert_eq!(run(""), vec![touch.clone()]);
    // The initializer writing its own instance stays allowed; the private helper changing the
    // field through `fill` is judged itself; the call on a parameter of unknown class is not
    // tied by its allowed caller any more.
    assert_eq!(
        run("attribution = \"lexical\"\n"),
        vec![
            report(
                "pkg/writers.py",
                5,
                5,
                "MUT201",
                "`_reset` writes `Model.fields` (by attribute) outside the write owners of `model`"
            ),
            report(
                "pkg/writers.py",
                9,
                5,
                "MUT201",
                "`public_set` writes `Model.fields` (by attribute) outside the write owners of `model`"
            ),
            touch,
            report(
                "pkg/writers.py",
                21,
                5,
                "MUT201",
                "`_touch_privately` writes `Model.fields` (through a helper) via `pkg.writers.fill` outside the write owners of `model`"
            ),
            report(
                "pkg/writers.py",
                25,
                5,
                "MUT207",
                "`call_seal` calls `seal` on an object of unknown class outside the call owners of `seal`: heki cannot tell whether it calls `Model.seal`"
            ),
        ]
    );
}

const INITIALIZED: &str = r#"from __future__ import annotations

REGISTRY: list[Model] = []


def _setup(model: Model) -> None:
    model.imports.append(model.name)
    model.seal()


class Model:
    def __init__(self, name: str, attr: str) -> None:
        self.name = name
        self.imports: list[str] = []
        self._process_validators()
        self._add_decorator(self)
        _setup(self)
        self.configure()
        self._first()
        self._assign(attr)
        self._both()
        self._other(REGISTRY[0])

    def seal(self) -> None:
        pass

    def _process_validators(self) -> None:
        self.imports.append(self.name)
        self.seal()

    @staticmethod
    def _add_decorator(model: Model) -> None:
        model.imports.append(model.name)
        model.seal()

    def configure(self) -> None:
        self.imports.append(self.name)
        self.seal()

    def _first(self) -> None:
        self._second()

    def _second(self) -> None:
        self.imports.append(self.name)
        self.seal()

    def _assign(self, attr: str) -> None:
        setattr(self, attr, [])

    def _both(self) -> None:
        self.imports.append(self.name)
        self.seal()

    def _other(self, other: Model) -> None:
        other.imports.append(other.name)
        other.seal()

    def rename(self, attr: str) -> None:
        self._both()
        self._rename()
        setattr(self, attr, [])

    def _rename(self) -> None:
        self.imports.append(self.name)
        self.seal()
"#;

#[test]
fn the_helpers_only_initialization_runs_on_its_own_self_stay_allowed() {
    let run = |attribution: &str| {
        let p = Project::new(&format!("attribution_initialized_{}", attribution.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT205\"]\n\n[[tool.heki.write-owners]]\nname = \"imports\"\ntargets = [\"Model.imports\"]\nunresolved = \"report\"\n{attribution}\n[[tool.heki.read-owners]]\nname = \"name\"\ntargets = [\"Model.name\"]\n{attribution}\n[[tool.heki.call-owners]]\nname = \"seal\"\ntargets = [\"Model.seal\"]\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", INITIALIZED);
        reports(&p)
    };
    let accesses = |line: u64, read_column: u64, func: &str, via: &str| {
        let at = |line: u64, column: u64, code: &str, what: &str, owners: &str| {
            report(
                "pkg/model.py",
                line,
                column,
                code,
                &format!("`{func}` {what}{via} outside the {owners}"),
            )
        };
        let call_line = if via.is_empty() { line + 1 } else { line };
        let write_column = if via.is_empty() { 9 } else { read_column };
        vec![
            at(
                line,
                write_column,
                "MUT201",
                "writes `Model.imports` (in place)",
                "write owners of `imports`",
            ),
            at(
                line,
                read_column,
                "MUT203",
                "reads `Model.name` (by attribute)",
                "read owners of `name`",
            ),
            at(
                call_line,
                write_column,
                "MUT204",
                "calls `Model.seal`",
                "call owners of `seal`",
            ),
        ]
    };
    let computed_name = report(
        "pkg/model.py",
        61,
        9,
        "MUT205",
        "`Model.rename` writes an attribute named at run time (with `setattr`) on `Model` outside the write owners of `imports`: heki cannot tell whether it writes `Model.imports`",
    );
    // Through the method on `self`, the static method and the module function handed `self`,
    // the public method, the chain of two helpers, and the computed name, the initializer
    // changes its own instance. `_both` also runs in `rename`, and `_other` gets an object that
    // is not the initializer's own.
    let mut call_graph = [
        accesses(22, 9, "Model.__init__", " via `pkg.model.Model._other`"),
        accesses(59, 9, "Model.rename", " via `pkg.model.Model._both`"),
        accesses(60, 9, "Model.rename", " via `pkg.model.Model._rename`"),
    ]
    .concat();
    call_graph.push(computed_name.clone());
    call_graph.sort();
    assert_eq!(run(""), call_graph);
    let mut lexical = [
        accesses(51, 29, "Model._both", ""),
        accesses(55, 30, "Model._other", ""),
        accesses(64, 29, "Model._rename", ""),
    ]
    .concat();
    lexical.push(computed_name);
    lexical.sort();
    assert_eq!(run("attribution = \"lexical\"\n"), lexical);
}

/// `(line, code, function)` of every report of `p`: the function is the first name a message
/// quotes.
fn sites(p: &Project) -> Vec<(u64, String, String)> {
    reports(p)
        .into_iter()
        .map(|(_, line, _, code, message)| {
            let func = message.split('`').nth(1).unwrap_or_default().to_owned();
            (line, code, func)
        })
        .collect()
}

const RESOLVER: &str = r#"class Resolver:
    def __init__(self) -> None:
        self._seen: set[str] = set()
        self._cache: dict[str, str] = {}

    def _label(self) -> str:
        return "plain"

    @classmethod
    def _kind(cls) -> str:
        return "plain"

    @staticmethod
    def _norm(name: str) -> str:
        return name
"#;

const RECEIVERS: &str = r#"from __future__ import annotations

from pkg.model import Resolver


class CanonicalResolver(Resolver):
    def add(self, name: str) -> str:
        self._cache[name] = self._norm(name)
        return f"{len(self._seen)}:{super()._label()}"

    @classmethod
    def describe(cls) -> str:
        return cls._kind()

    def maybe(self, peer: Resolver, flag: bool) -> int:
        obj = self if flag else peer
        return len(obj._seen)

    def peer(self, other: Resolver) -> int:
        return len(other._seen)

    def through_class(self) -> str:
        return Resolver._norm(self._label())

    def nested(self) -> object:
        def inner() -> int:
            return len(self._seen)

        return inner

    @staticmethod
    def stat(r: Resolver) -> int:
        return len(r._seen)

    def go(self) -> int:
        return _count(self) + count(self)

    def assign(self, name: str) -> None:
        setattr(self, name, {})


def _count(r: Resolver) -> int:
    return len(r._seen)


def count(r: Resolver) -> int:
    return len(r._seen)
"#;

#[test]
fn own_receiver_allows_the_accesses_through_the_receiver_of_the_judging_method() {
    let run = |keys: &str| {
        let p = Project::new(&format!("own_receiver_{}", keys.len()));
        let contract = |section: &str, who: &str, extra: &str| {
            format!(
                "[[tool.heki.{section}]]\nname = \"{section}\"\ntargets = [\"pkg.model.Resolver._*\"]\nforbidden-{who} = [\"pkg.parser._*\"]\n{extra}{keys}\n"
            )
        };
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT205\"]\n\n{}{}{}",
                contract("write-owners", "writers", "unresolved = \"report\"\n"),
                contract("read-owners", "readers", ""),
                contract("call-owners", "callers", ""),
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", RESOLVER)
        .write("pkg/parser/__init__.py", "")
        .write("pkg/parser/_keys.py", RECEIVERS);
        sites(&p)
    };
    let at = |line: u64, code: &str, func: &str| (line, code.to_owned(), func.to_owned());
    // Another parameter, a static method called through the class, a nested `def`, a static
    // method's parameter, and a function's parameter stay reported.
    let kept = || {
        vec![
            at(20, "MUT203", "CanonicalResolver.peer"),
            at(23, "MUT204", "CanonicalResolver.through_class"),
            at(27, "MUT203", "CanonicalResolver.nested.<locals>.inner"),
            at(33, "MUT203", "CanonicalResolver.stat"),
            at(47, "MUT203", "count"),
        ]
    };
    let mut lexical = kept();
    lexical.insert(4, at(43, "MUT203", "_count"));
    assert_eq!(
        run("attribution = \"lexical\"\nown-receiver = \"allow\"\n"),
        lexical
    );
    // The private helper hands its read to `go`, whose own `self` it reads.
    assert_eq!(run("own-receiver = \"allow\"\n"), kept());
    // Without the key, every access through the receiver is reported too: the item store and
    // the reads of `self`, the static method called through `self`, `super()`, `cls`, an object
    // that may be `self`, and an attribute named at run time on `self`.
    let receivers = vec![
        at(8, "MUT201", "CanonicalResolver.add"),
        at(8, "MUT203", "CanonicalResolver.add"),
        at(8, "MUT204", "CanonicalResolver.add"),
        at(9, "MUT203", "CanonicalResolver.add"),
        at(9, "MUT204", "CanonicalResolver.add"),
        at(13, "MUT204", "CanonicalResolver.describe"),
        at(17, "MUT203", "CanonicalResolver.maybe"),
        at(23, "MUT204", "CanonicalResolver.through_class"),
        at(39, "MUT205", "CanonicalResolver.assign"),
    ];
    let mut without: Vec<_> = lexical.iter().cloned().chain(receivers).collect();
    without.sort();
    assert_eq!(
        run("attribution = \"lexical\"\nown-receiver = \"report\"\n"),
        without
    );
}

#[test]
fn own_receiver_leaves_only_the_read_through_a_parameter_of_the_subclass_module() {
    let p = Project::new("own_receiver_repro");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\"]\n\n[[tool.heki.read-owners]]\nname = \"host-private-read\"\ntargets = [\"pkg.model.Resolver._*\"]\nforbidden-readers = [\"pkg.parser._*\"]\nattribution = \"lexical\"\nown-receiver = \"allow\"\n\n[[tool.heki.call-owners]]\nname = \"host-private-call\"\ntargets = [\"pkg.model.Resolver._*\"]\nforbidden-callers = [\"pkg.parser._*\"]\nattribution = \"lexical\"\nown-receiver = \"allow\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Resolver:\n    def __init__(self) -> None:\n        self._seen: set[str] = set()\n",
    )
    .write("pkg/parser/__init__.py", "")
    .write(
        "pkg/parser/_keys.py",
        r#"from __future__ import annotations

from pkg.model import Resolver


class CanonicalResolver(Resolver):
    def __init__(self) -> None:
        super().__init__()
        self._form = "canonical"

    def add(self, name: str) -> str:
        return f"{self._form}:{name}:{len(self._seen)}"

    @classmethod
    def describe(cls) -> str:
        return cls._label()

    @classmethod
    def _label(cls) -> str:
        return "canonical"


def other(resolver: Resolver) -> int:
    return len(resolver._seen)
"#,
    );
    assert_eq!(
        reports(&p),
        vec![report(
            "pkg/parser/_keys.py",
            24,
            16,
            "MUT203",
            "`other` reads `pkg.model.Resolver._seen` (by attribute) inside the forbidden readers of `host-private-read`"
        )]
    );
}

const CAPTURING: &str = r#"class Model:
    def __init__(self) -> None:
        self.imports: list[str] = []
        self._seen: set[str] = set()

    def _fmt(self, x: str) -> str:
        return x


class Comprehension(Model):
    def __init__(self, xs: list[str]) -> None:
        super().__init__()
        [self.imports.append(x) for x in xs]


class Generator(Model):
    def __init__(self, xs: list[str]) -> None:
        super().__init__()
        any(self.imports.append(x) for x in xs)


class Anonymous(Model):
    def __init__(self, xs: list[str]) -> None:
        super().__init__()
        list(map(lambda x: self.imports.append(x), xs))


class Nested(Model):
    def __init__(self, xs: list[str]) -> None:
        super().__init__()

        def add(x: str) -> None:
            self.imports.append(x)

        for x in xs:
            add(x)


class Named(Model):
    def __init__(self, xs: list[str]) -> None:
        super().__init__()
        [setattr(self, x, None) for x in xs]


class Peer(Model):
    def __init__(self, xs: list[str], peer: Model) -> None:
        super().__init__()
        [peer.imports.append(x) for x in xs]


class Later(Model):
    def __init__(self) -> None:
        super().__init__()
        self.later = lambda x: self.imports.append(x)

    def run(self) -> None:
        self.later("x")


class Rebound(Model):
    def __init__(self, xs: list[str], peer: Model) -> None:
        self = peer
        [self.imports.append(x) for x in xs]


class Nonlocal(Model):
    def __init__(self, xs: list[str], peer: Model) -> None:
        super().__init__()

        def swap() -> None:
            nonlocal self
            self = peer

        swap()
        any(self.imports.append(x) for x in xs)
"#;

const CAPTURING_SUB: &str = r#"from pkg.model import Model


class Sub(Model):
    def comprehension(self, xs: list[str]) -> list[str]:
        return [self._fmt(x) for x in xs if x in self._seen]

    def generator(self, xs: list[str]) -> list[str]:
        return list(self._fmt(x) for x in xs if x in self._seen)

    def anonymous(self, xs: list[str]) -> list[str]:
        return list(map(lambda x: self._fmt(x), xs))

    def private_def(self, xs: list[str]) -> list[str]:
        def _one(x: str) -> str:
            return self._fmt(x)

        return [_one(x) for x in xs]

    def public_def(self, xs: list[str]) -> list[str]:
        def one(x: str) -> str:
            return self._fmt(x)

        return [one(x) for x in xs]

    def peer(self, peer: Model, xs: list[str]) -> list[str]:
        return [peer._fmt(x) for x in xs]
"#;

#[test]
fn a_nested_scope_uses_the_parameters_of_the_function_enclosing_it() {
    let run = |attribution: &str, version: &str| {
        let p = Project::new(&format!("captured_{attribution}_{version}"));
        let contract = |section: &str, keys: &str| {
            format!(
                "[[tool.heki.{section}]]\nname = \"{section}\"\n{keys}attribution = \"{attribution}\"\n\n"
            )
        };
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\", \"MUT205\"]\n\n{}{}{}",
                contract(
                    "write-owners",
                    "targets = [\"pkg.model.Model.imports\"]\nallowed-writers = [\"pkg.model.Model.allowed\"]\nunresolved = \"report\"\n"
                ),
                contract(
                    "read-owners",
                    "targets = [\"pkg.model.Model._seen\"]\nforbidden-readers = [\"pkg.sub.*\"]\nown-receiver = \"allow\"\n"
                ),
                contract(
                    "call-owners",
                    "targets = [\"pkg.model.Model._fmt\"]\nforbidden-callers = [\"pkg.sub.*\"]\nown-receiver = \"allow\"\n"
                ),
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", CAPTURING)
        .write("pkg/sub.py", CAPTURING_SUB);
        let (code, stdout, stderr) =
            p.check(&["--output-format", "json", "--target-version", version]);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let mut out: Vec<(String, u64, String, String)> = diags
            .iter()
            .map(|d| {
                let message = d["message"].as_str().unwrap();
                (
                    d["path"].as_str().unwrap().replace('\\', "/"),
                    d["line"].as_u64().unwrap(),
                    d["rule_code"].as_str().unwrap().to_owned(),
                    message.split('`').nth(1).unwrap_or_default().to_owned(),
                )
            })
            .collect();
        out.sort();
        out
    };
    let at = |path: &str, line: u64, code: &str, func: &str| {
        (
            format!("pkg/{path}.py"),
            line,
            code.to_owned(),
            func.to_owned(),
        )
    };
    // A comprehension, a generator expression, a lambda, and a nested `def` an initializer runs
    // write its own `self` (a name written on it at run time too), and the methods' own
    // receivers allow the reads and calls of their scopes, a generator expression or a
    // comprehension calling a private nested `def` included, whether the comprehension has a
    // scope of its own (3.11) or not. Another parameter, a `self` the method or a nested scope
    // rebinds, a lambda an initializer stores that runs later elsewhere, and a public nested
    // `def` (a function of its own, as a public helper) stay reported.
    for version in ["py311", "py313"] {
        assert_eq!(
            run("call-graph", version),
            vec![
                at("model", 48, "MUT201", "Peer.__init__"),
                at("model", 54, "MUT201", "Later.__init__.<locals>.<lambda>"),
                at("model", 63, "MUT201", "Rebound.__init__"),
                at(
                    "model",
                    75,
                    "MUT205",
                    "Nonlocal.__init__.<locals>.<genexpr>"
                ),
                at("sub", 22, "MUT204", "Sub.public_def.<locals>.one"),
                at("sub", 27, "MUT204", "Sub.peer"),
            ],
            "{version}"
        );
    }
    // Judged lexically, a lambda, comprehension, or generator expression is part of the method
    // holding it wherever it runs (the stored lambda too), and a nested `def` is judged by itself.
    for version in ["py311", "py313"] {
        assert_eq!(
            run("lexical", version),
            vec![
                at("model", 48, "MUT201", "Peer.__init__"),
                at("model", 63, "MUT201", "Rebound.__init__"),
                at("model", 75, "MUT205", "Nonlocal.__init__"),
                at("sub", 16, "MUT204", "Sub.private_def.<locals>._one"),
                at("sub", 22, "MUT204", "Sub.public_def.<locals>.one"),
                at("sub", 27, "MUT204", "Sub.peer"),
            ],
            "{version}"
        );
    }
}

#[test]
fn an_unknown_attribution_or_own_receiver_value_is_a_configuration_error() {
    for (section, keys) in [
        ("write-owners", "targets = [\"Model.fields\"]"),
        ("read-owners", "targets = [\"Model.fields\"]"),
        ("call-owners", "targets = [\"Model.seal\"]"),
    ] {
        let p = Project::new(&format!("attribution_unknown_{}", section.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\"]\n\n[[tool.heki.{section}]]\nname = \"c\"\n{keys}\nattribution = \"callers\"\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL);
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(
            stderr.contains("attribution") && stderr.contains("`call-graph` or `lexical`"),
            "{stderr}"
        );
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\", \"MUT203\", \"MUT204\"]\n\n[[tool.heki.{section}]]\nname = \"c\"\n{keys}\nown-receiver = \"self\"\n"
            ),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(
            stderr.contains("own-receiver") && stderr.contains("`report` or `allow`"),
            "{stderr}"
        );
    }
}

const CLASS_STORE: &str = r#"class Store:
    def __init__(self) -> None:
        self.children: dict[str, int] = {}

    def register(self, name: str) -> str:
        return name


DEFAULT = Store()
"#;

const CLASS_STATEMENTS: &str = r#"from __future__ import annotations
from pkg.store import DEFAULT


def _peek():
    return DEFAULT.children


def tag(value):
    def wrap(cls):
        return cls

    return wrap


@tag(DEFAULT.register("decorated"))
class Cls(dict, extra=DEFAULT.children):
    table = DEFAULT.children
    key = DEFAULT.register("cls")
    peeked = _peek()
    pick = lambda self: DEFAULT.children
    rows = [DEFAULT.children for _ in range(2)]
    count = len(DEFAULT.children)

    class Inner:
        nested = DEFAULT.children

    def method(self):
        return DEFAULT.children


top = DEFAULT.children
DEFAULT.register("top")
_peek()


def make():
    class Local:
        made = DEFAULT.children

    return Local


def install():
    global Made

    class Made:
        built = DEFAULT.children
"#;

/// `(line, code, owner)` of every report of `p`: the owner is the function or class a report
/// names first.
fn owners(p: &Project) -> Vec<(u64, String, String)> {
    let named = |m: &str| m.split('`').nth(1).unwrap().to_owned();
    let mut rows: Vec<_> = (reports(p).into_iter())
        .map(|(_, line, _, code, message)| (line, code, named(&message)))
        .collect();
    rows.sort();
    rows
}

fn owned(rows: &[(u64, &str, &str)]) -> Vec<(u64, String, String)> {
    let mut rows: Vec<_> = (rows.iter())
        .map(|&(line, code, owner)| (line, code.to_owned(), owner.to_owned()))
        .collect();
    rows.sort();
    rows
}

#[test]
fn the_code_of_a_class_statement_the_module_body_runs_is_the_classs() {
    // Module code of another file at the offsets of `Cls`'s statement in `pkg/m.py`.
    let padding: Vec<String> = (CLASS_STATEMENTS.lines().take(17))
        .map(|l| format!("#{l}"))
        .collect();
    let other = format!(
        "{}\nfrom pkg.store import DEFAULT\nvalue = DEFAULT.children\n",
        padding.join("\n")
    );
    let run = |attribution: &str, allowed: &str| {
        let name = format!("class_statements_{}_{}", attribution.len(), allowed.len());
        let p = Project::new(&name);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT203\", \"MUT204\", \"MUT206\", \"MUT207\"]\n\n[[tool.heki.read-owners]]\nname = \"store\"\ntargets = [\"Store.children\"]\nallowed-readers = [\"pkg.store\"{allowed}]\nunresolved = \"report\"\n{attribution}\n[[tool.heki.call-owners]]\nname = \"registry\"\ntargets = [\"Store.register\"]\nallowed-callers = [\"pkg.store\"{allowed}]\nunresolved = \"report\"\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/store.py", CLASS_STORE)
        .write("pkg/m.py", CLASS_STATEMENTS)
        .write("pkg/other.py", &other);
        owners(&p)
    };
    let lexical = "attribution = \"lexical\"\n";
    // The decorator is the module body's, as a function's decorator is; the bases, keywords and
    // body are the class's (a lambda and a comprehension in it too), a nested class's its own,
    // and a class made per call (local, or under `global`) its function's.
    let module_and_functions = [
        (16, "MUT204", "<module>"),
        (19, "MUT203", "<module>"),
        (29, "MUT203", "Cls.method"),
        (32, "MUT203", "<module>"),
        (33, "MUT204", "<module>"),
        (39, "MUT203", "make"),
        (48, "MUT203", "install"),
    ];
    let class_code = [
        (17, "MUT203", "Cls"),
        (18, "MUT203", "Cls"),
        (19, "MUT204", "Cls"),
        (22, "MUT203", "Cls"),
        (23, "MUT203", "Cls"),
        (26, "MUT203", "Cls.Inner"),
    ];
    let with = |extra: &[(u64, &'static str, &'static str)]| {
        let rows: Vec<_> = (module_and_functions.iter().chain(extra))
            .copied()
            .collect();
        owned(&rows)
    };
    // Judged lexically, `_peek` keeps its read and the lambda's is the class's; by the call graph
    // `_peek`'s callers take its read over (the class at its call in the class body, the module
    // body at its own call), and the lambda, which no code calls, keeps its own.
    let lexical_peek = [(6, "MUT203", "_peek"), (21, "MUT203", "Cls")];
    let lambda = (21, "MUT203", "Cls.<locals>.<lambda>");
    let call_graph_peek = [(20, "MUT203", "Cls"), (34, "MUT203", "<module>"), lambda];
    let all = |peek: &[(u64, &'static str, &'static str)]| {
        let rows: Vec<_> = (class_code.iter().chain(peek)).copied().collect();
        with(&rows)
    };
    assert_eq!(run(lexical, ""), all(&lexical_peek));
    assert_eq!(run("", ""), all(&call_graph_peek));
    // Naming the class allows the code of its statement, the lambda in it, its nested class, and
    // its methods, not the module body's.
    let allowed = ", \"pkg.m.Cls\"";
    let outside_class = |extra: &[(u64, &'static str, &'static str)]| {
        let rows: Vec<_> = (module_and_functions.iter())
            .filter(|(_, _, owner)| !owner.starts_with("Cls."))
            .chain(extra)
            .copied()
            .collect();
        owned(&rows)
    };
    assert_eq!(
        run(lexical, allowed),
        outside_class(&[(6, "MUT203", "_peek")])
    );
    assert_eq!(
        run("", allowed),
        outside_class(&[(34, "MUT203", "<module>")])
    );
}

const ABBR: &str = r#"class AbbrProcessor:
    def __init__(self, abbrs: dict[str, str]) -> None:
        self.abbrs = abbrs

    def run(self, line: str) -> None:
        key, _, title = line.partition("=")
        self.abbrs[key] = title

    def forget(self) -> None:
        self.abbrs = {}

    def clear(self) -> None:
        self.abbrs.clear()


class InlineProcessor(AbbrProcessor):
    def expand(self, line: str) -> None:
        self.abbrs.pop(line, None)


class Copying:
    def __init__(self, abbrs: dict[str, str]) -> None:
        self.abbrs = dict(abbrs)

    def run(self, line: str) -> None:
        self.abbrs[line] = line


class AbbrExtension:
    def __init__(self) -> None:
        self.abbrs: dict[str, str] = {}
        self.processor = AbbrProcessor(self.abbrs)
        self.inline = InlineProcessor(abbrs=self.abbrs)
        self.copying = Copying(self.abbrs)

    def reset(self) -> None:
        self.abbrs.clear()
        self.processor.clear()


def direct(ext: AbbrExtension) -> None:
    ext.processor.abbrs["x"] = "y"
"#;

const RENDER: &str = r#"from pkg.abbr import AbbrExtension


class Renderer:
    def __init__(self, abbrs: dict[str, str]) -> None:
        self.abbrs = abbrs

    def render(self, word: str) -> str:
        return self.abbrs.setdefault(word, word)


def renderer(ext: AbbrExtension) -> Renderer:
    return Renderer(ext.abbrs)


def label(ext: AbbrExtension) -> None:
    ext.abbrs["x"] = "x"
"#;

/// The abbreviation project with `contract` (a TOML table of `tool.heki`) and the rules `select`.
fn abbreviations(name: &str, select: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [{select}]\n\n{contract}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/abbr.py", ABBR)
    .write("pkg/render.py", RENDER);
    p
}

/// The message of a write of `target` by `func` changing in place the object the attribute `holder`
/// holds, which `target` names through another attribute holding the same object.
fn shared(func: &str, target: &str, holder: &str, contract: &str) -> String {
    format!(
        "`{func}` writes `{target}` (in place) through `{holder}`, which holds the same object, outside the write owners of `{contract}`"
    )
}

#[test]
fn a_change_of_a_container_another_attribute_holds_writes_that_attribute() {
    let p = abbreviations(
        "shared_container_holder",
        "\"MUT201\"",
        "[[tool.heki.write-owners]]\nname = \"abbreviations\"\ntargets = [\"pkg.abbr.AbbrExtension.abbrs\"]\nallowed-writers = [\"pkg.abbr.AbbrExtension.reset\"]\n",
    );
    // The processors a construction hands the dict to change it in place: by position, by
    // keyword, through a subclass inheriting the `__init__`, through the attribute holding the
    // processor, and in another module. Rebinding the processor's attribute, the copy, and the
    // clear only the allowed writer runs stay silent. The extension's own write names no other
    // holder.
    let target = "pkg.abbr.AbbrExtension.abbrs";
    let writes = |func: &str, holder: &str| shared(func, target, holder, "abbreviations");
    assert_eq!(
        reports(&p),
        vec![
            report(
                "pkg/abbr.py",
                7,
                9,
                "MUT201",
                &writes("AbbrProcessor.run", "pkg.abbr.AbbrProcessor.abbrs")
            ),
            report(
                "pkg/abbr.py",
                18,
                9,
                "MUT201",
                &writes("InlineProcessor.expand", "pkg.abbr.InlineProcessor.abbrs")
            ),
            report(
                "pkg/abbr.py",
                42,
                5,
                "MUT201",
                &writes("direct", "pkg.abbr.AbbrProcessor.abbrs")
            ),
            report(
                "pkg/render.py",
                9,
                16,
                "MUT201",
                &writes("Renderer.render", "pkg.render.Renderer.abbrs")
            ),
            report(
                "pkg/render.py",
                17,
                5,
                "MUT201",
                "`label` writes `pkg.abbr.AbbrExtension.abbrs` (in place) outside the write owners of `abbreviations`",
            ),
        ]
    );
}

#[test]
fn a_change_through_the_holder_writes_the_attributes_handed_its_container() {
    // The other way: the extension's own changes of its dict write the processors' attribute,
    // and so does the renderer handed the same dict. A subclass instance holds it too, so the
    // write through a processor changes what other processors hold.
    let p = abbreviations(
        "shared_container_handed",
        "\"MUT201\"",
        "[[tool.heki.write-owners]]\nname = \"processors\"\ntargets = [\"pkg.abbr.AbbrProcessor.abbrs\"]\nallowed-writers = [\"pkg.abbr.AbbrProcessor\", \"pkg.abbr.InlineProcessor\"]\n",
    );
    let target = "pkg.abbr.AbbrProcessor.abbrs";
    let writes = |func: &str, holder: &str| shared(func, target, holder, "processors");
    assert_eq!(
        reports(&p),
        vec![
            report(
                "pkg/abbr.py",
                37,
                9,
                "MUT201",
                &writes("AbbrExtension.reset", "pkg.abbr.AbbrExtension.abbrs")
            ),
            report(
                "pkg/abbr.py",
                42,
                5,
                "MUT201",
                "`direct` writes `pkg.abbr.AbbrProcessor.abbrs` (in place), an object other `pkg.abbr.AbbrProcessor` instances hold too, outside the write owners of `processors`",
            ),
            report(
                "pkg/render.py",
                9,
                16,
                "MUT201",
                &writes("Renderer.render", "pkg.render.Renderer.abbrs")
            ),
            report(
                "pkg/render.py",
                17,
                5,
                "MUT201",
                &writes("label", "pkg.abbr.AbbrExtension.abbrs")
            ),
        ]
    );
    // An entry target: the write of the entry through the extension's attribute.
    let p = abbreviations(
        "shared_container_handed_entry",
        "\"MUT201\"",
        "[[tool.heki.write-owners]]\nname = \"processor\"\ntargets = ['pkg.abbr.AbbrProcessor.abbrs[\"x\"]']\nallowed-writers = [\"pkg.abbr.AbbrProcessor.clear\"]\n",
    );
    let entry = "pkg.abbr.AbbrProcessor.abbrs[\"x\"]";
    assert_eq!(
        reports(&p),
        vec![
            report(
                "pkg/abbr.py",
                42,
                5,
                "MUT201",
                &format!(
                    "`direct` writes `{entry}` (in place), an object other `pkg.abbr.AbbrProcessor` instances hold too, outside the write owners of `processor`"
                ),
            ),
            report(
                "pkg/render.py",
                17,
                5,
                "MUT201",
                &shared("label", entry, "pkg.abbr.AbbrExtension.abbrs", "processor")
            ),
        ]
    );
}

#[test]
fn a_table_naming_several_holders_names_the_other_one() {
    // The table selects the extension's and the processors' attributes: the direct write of
    // the extension's names the processor holding the dict too.
    let p = abbreviations(
        "shared_container_table",
        "\"MUT201\"",
        "[[tool.heki.write-owners]]\nname = \"abbr\"\ntargets = [{ classes = { modules = [\"pkg.abbr\"] }, attributes = \"abbrs\" }]\nallowed-writers = [\"pkg.abbr\"]\n",
    );
    assert_eq!(
        reports(&p),
        vec![
            report(
                "pkg/render.py",
                9,
                16,
                "MUT201",
                &shared(
                    "Renderer.render",
                    "pkg.abbr.AbbrExtension.abbrs",
                    "pkg.render.Renderer.abbrs",
                    "abbr"
                )
            ),
            report(
                "pkg/render.py",
                17,
                5,
                "MUT201",
                "`label` writes `pkg.abbr.AbbrExtension.abbrs` (in place), an object `pkg.abbr.AbbrProcessor.abbrs` holds too, outside the write owners of `abbr`",
            ),
        ]
    );
}

#[test]
fn an_effect_boundary_forbids_a_change_through_another_holder() {
    let p = abbreviations(
        "shared_container_boundary",
        "\"EFF201\"",
        "[[tool.heki.effect-boundaries]]\nname = \"render\"\nscopes = [{ modules = [\"pkg.render\"] }]\nforbid-writes = [\"pkg.abbr.AbbrExtension.abbrs\"]\n",
    );
    let forbids = |func: &str| {
        format!(
            "`{func}` writes `pkg.abbr.AbbrExtension.abbrs` (in place), which effect boundary `render` forbids"
        )
    };
    assert_eq!(
        reports(&p),
        vec![
            report(
                "pkg/render.py",
                9,
                16,
                "EFF201",
                &forbids("Renderer.render")
            ),
            report("pkg/render.py", 17, 5, "EFF201", &forbids("label")),
        ]
    );
}

#[test]
fn an_effect_boundary_keeps_the_writes_of_two_holders_apart() {
    // Each write names the attribute it is made through when a forbidden target names it (an
    // entry target too), so the two writes keep their own reports.
    let store = "class Store:\n    def __init__(self) -> None:\n        self.data: dict[str, int] = {}\n\n    def view(self) -> \"View\":\n        return View(self.data)\n\n\nclass View:\n    def __init__(self, data: dict[str, int]) -> None:\n        self.data = data\n\n\ndef update(store: Store, view: View) -> None:\n    store.data[\"count\"] = 1\n    view.data[\"count\"] = 2\n";
    let run = |name: &str, view_target: &str| {
        let p = Project::new(name);
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"render\"\nscopes = [{{ modules = [\"pkg.store\"] }}]\nforbid-writes = [\"pkg.store.Store.data\", '{view_target}']\n"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/store.py", store);
        reports(&p)
    };
    let forbids = |target: &str| {
        format!("`update` writes `{target}` (in place), which effect boundary `render` forbids")
    };
    for (name, view_target) in [
        ("shared_container_two_holders", "pkg.store.View.data"),
        (
            "shared_container_two_holders_entry",
            "pkg.store.View.data[\"count\"]",
        ),
    ] {
        assert_eq!(
            run(name, view_target),
            vec![
                report(
                    "pkg/store.py",
                    15,
                    5,
                    "EFF201",
                    &forbids("pkg.store.Store.data")
                ),
                report("pkg/store.py", 16, 5, "EFF201", &forbids(view_target)),
            ],
            "{view_target}"
        );
    }
}

const NODES: &str = r#"class Node:
    def __init__(self, registry: dict[str, int]) -> None:
        self.registry = registry

    def child(self) -> "Node":
        return Node(self.registry)

    def register(self, name: str) -> None:
        self.registry[name] = len(self.registry)


class Leaf:
    def __init__(self, registry: dict[str, int]) -> None:
        self.registry = registry

    def register(self, name: str) -> None:
        self.registry[name] = 0
"#;

const MODELS: &str = r#"class Model:
    def __init__(self, data: dict[str, int]) -> None:
        self.data = data
        self.data.setdefault("count", 0)


class Parser:
    def __init__(self) -> None:
        self.data: dict[str, int] = {}

    def build(self) -> Model:
        return Model(self.data)


class Config:
    def __init__(self, values: dict[str, int]) -> None:
        self.values = values
        self.values.setdefault("count", 0)


class App:
    def __init__(self) -> None:
        self.values: dict[str, int] = {}
        self.config = Config(self.values)


class Worker:
    def __init__(self, values: dict[str, int]) -> None:
        self.values = values

    def run(self) -> None:
        self.values["runs"] = 1


class Pool:
    def __init__(self) -> None:
        self.values: dict[str, int] = {}
        self.workers = []
        for _ in range(2):
            self.workers.append(Worker(self.values))


class Settings:
    def __init__(self, options: dict[str, int]) -> None:
        self.options = options


class Service:
    def __init__(self) -> None:
        self.options: dict[str, int] = {}
        self.options["retries"] = 3
        self.settings = Settings(self.options)

    def tune(self) -> None:
        self.options["retries"] = 5
"#;

/// The project of the nodes and models with one `write-owners` contract on `targets`, allowing
/// `Node.child` and the writes through the receiver.
fn graph(name: &str, targets: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"graph\"\ntargets = [{targets}]\nallowed-writers = [\"pkg.nodes.Node.child\"]\nown-receiver = \"allow\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/nodes.py", NODES)
    .write("pkg/models.py", MODELS);
    p
}

#[test]
fn instances_sharing_one_container_change_it_for_each_other() {
    let p = graph(
        "shared_container_instances",
        "\"pkg.nodes.Node.registry\", \"pkg.nodes.Leaf.registry\", \"pkg.models.Model.data\", \"pkg.models.Config.values\", \"pkg.models.Worker.values\"",
    );
    // A node hands its own registry to the node it makes, every model a parser builds holds the
    // parser's dict, and the workers a pool makes in a loop hold the pool's: one instance's
    // change, in its own method or its initialization, changes what the others hold. A leaf
    // never shares its registry, and the app builds one config.
    let other = |func: &str, target: &str, class: &str| {
        format!(
            "`{func}` writes `{target}` (in place), an object other `{class}` instances hold too, outside the write owners of `graph`"
        )
    };
    assert_eq!(
        reports(&p),
        vec![
            report(
                "pkg/models.py",
                4,
                9,
                "MUT201",
                &other(
                    "Model.__init__",
                    "pkg.models.Model.data",
                    "pkg.models.Model"
                )
            ),
            report(
                "pkg/models.py",
                32,
                9,
                "MUT201",
                &other(
                    "Worker.run",
                    "pkg.models.Worker.values",
                    "pkg.models.Worker"
                )
            ),
            report(
                "pkg/nodes.py",
                9,
                9,
                "MUT201",
                &other("Node.register", "pkg.nodes.Node.registry", "pkg.nodes.Node")
            ),
        ]
    );
}

#[test]
fn the_initialization_handing_a_container_on_fills_it_first() {
    // The service fills its dict in its `__init__` before it hands it to the settings: only the
    // later change in `tune` changes what the settings hold.
    let p = graph("shared_container_set_up", "\"pkg.models.Settings.options\"");
    assert_eq!(
        reports(&p),
        vec![report(
            "pkg/models.py",
            55,
            9,
            "MUT201",
            &shared(
                "Service.tune",
                "pkg.models.Settings.options",
                "pkg.models.Service.options",
                "graph"
            ),
        )]
    );
}

const TYPED_MODEL: &str = r#"from typing import Any


class Model:
    def __init__(self) -> None:
        self._data: dict[str, int] = {}
        self._other: dict[str, int] = {}

    def _write(self, v: int) -> None:
        self._data = {"v": v}


def poke(model: Any) -> None:
    model._data = {}
"#;

const TYPED_STORE: &str = r#"from typing import Any

from pkg.model import Model


class Store:
    def replace(self, model: Model, v: int) -> None:
        model._write(v)

    def replace_other(self, model: Model, other: Any) -> None:
        model._write(1)
        other._other = {}
"#;

const TYPED_PHASES: &str = r#"from typing import Any, Protocol

from pkg.model import Model, poke


class DStore(Protocol):
    def replace(self, model: Any, v: int) -> None:
        """Replace."""

    def replace_other(self, model: Any, other: Any) -> None:
        """Replace."""


def rewrite(store: DStore, model: Any, v: int) -> None:
    store.replace(model, v)


def rewrite_twice(store: DStore, model: Any) -> None:
    rewrite(store, model, 3)


def rewrite_other(store: DStore, model: Any, other: Any) -> None:
    store.replace_other(model, other)


def untyped_writer(model: Any) -> None:
    poke(model)


def through_untyped_writer(model: Any) -> None:
    untyped_writer(model)


class Writer:
    def __init__(self, store: DStore) -> None:
        self._store = store

    def through_helper(self, model: Model) -> None:
        rewrite(self._store, model, 1)

    def through_two_helpers(self, model: Model) -> None:
        rewrite_twice(self._store, model)

    def directly(self, model: Model) -> None:
        self._store.replace(model, 2)

    def other_untyped(self, model: Model, other: Model) -> None:
        rewrite_other(self._store, model, other)

    def untyped_callee(self, model: Model) -> None:
        through_untyped_writer(model)
"#;

#[test]
fn a_typed_callees_write_through_an_untyped_helper_is_not_the_callers() {
    let run = |attribution: &str| {
        let p = Project::new(&format!("attribution_typed_callee_{}", attribution.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"private\"\ntargets = [{{ classes = \"pkg.model.Model\", attributes = \"_*\" }}]\nforbidden-writers = [\"pkg.parser.*\"]\nown-receiver = \"allow\"\nfresh-objects = \"allow\"\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", TYPED_MODEL)
        .write("pkg/parser/__init__.py", "")
        .write("pkg/parser/store.py", TYPED_STORE)
        .write("pkg/parser/_phases.py", TYPED_PHASES);
        reports(&p)
    };
    // `through_helper`, `through_two_helpers` and `directly` hand the model to `Store.replace`,
    // which types it: its own write is judged there, not charged to the caller. The helper that
    // hands on a parameter the callee does not type, and the untyped writer, stay reported.
    let other = report(
        "pkg/parser/_phases.py",
        48,
        9,
        "MUT201",
        "`Writer.other_untyped` writes `pkg.model.Model._other` (through a helper) via `pkg.parser._phases.rewrite_other` inside the forbidden writers of `private`",
    );
    let untyped = report(
        "pkg/parser/_phases.py",
        51,
        9,
        "MUT201",
        "`Writer.untyped_callee` writes `pkg.model.Model._data` (through a helper) via `pkg.parser._phases.through_untyped_writer` inside the forbidden writers of `private`",
    );
    assert_eq!(
        run("attribution = \"lexical\"\n"),
        vec![other.clone(), untyped.clone()]
    );
    // Call-graph attribution also judges the typed callee's own sites.
    assert_eq!(
        run(""),
        vec![
            other,
            untyped,
            report(
                "pkg/parser/store.py",
                8,
                9,
                "MUT201",
                "`Store.replace` writes `pkg.model.Model._data` (by attribute) via `pkg.model.Model._write` inside the forbidden writers of `private`"
            ),
            report(
                "pkg/parser/store.py",
                11,
                9,
                "MUT201",
                "`Store.replace_other` writes `pkg.model.Model._data` (by attribute) via `pkg.model.Model._write` inside the forbidden writers of `private`"
            ),
        ]
    );
}

const TYPED_CLASSES: &str = r#"class Record:
    dirty: bool = False

    def mark_dirty(self):
        self.dirty = True


class Invoice(Record):
    total: int = 0


class Rush(Invoice):
    pass


def _mark_base(record: Record):
    record.mark_dirty()


def _mark_target(invoice: Invoice):
    invoice.mark_dirty()


def _mark_sub(rush: Rush):
    rush.mark_dirty()


def _base_helper(obj):
    _mark_base(obj)


def _target_helper(obj):
    _mark_target(obj)


def _sub_helper(obj):
    _mark_sub(obj)


def base_typed(invoice: Invoice):
    _base_helper(invoice)


def target_typed(invoice: Invoice):
    _target_helper(invoice)


def sub_typed(rush: Rush):
    _sub_helper(rush)
"#;

#[test]
fn a_callee_typed_with_a_base_class_of_the_target_is_still_followed_through_a_helper() {
    let run = |attribution: &str| {
        let p = Project::new(&format!("attribution_typed_base_{}", attribution.len()));
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\nname = \"billing\"\ntargets = [\"pkg.m.Invoice.dirty\"]\nforbidden-writers = [\"pkg.m\"]\n{attribution}"
            ),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/m.py", TYPED_CLASSES);
        reports(&p)
    };
    // Typed with the target's class or a subclass, the callee's own write is judged there; typed
    // with `Record`, a base class, it is no write of `Invoice.dirty` that heki judges there.
    let base = report(
        "pkg/m.py",
        41,
        5,
        "MUT201",
        "`base_typed` writes `pkg.m.Invoice.dirty` (through a helper) via `pkg.m._base_helper` inside the forbidden writers of `billing`",
    );
    assert_eq!(run("attribution = \"lexical\"\n"), vec![base.clone()]);
    assert_eq!(run(""), vec![base]);
}

const NAMED_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201", "MUT203", "MUT204"]

[[tool.heki.write-owners]]
name = "order-status"
targets = ["shop.core.models.Order.status"]
allowed-writers = ["shop.core.store.Store.*"]

[[tool.heki.read-owners]]
name = "order-total"
targets = ["shop.core.models.Order.total"]
allowed-readers = ["shop.core.store.Store.*"]

[[tool.heki.call-owners]]
name = "refunds"
targets = ["shop.core.payments.pay_back"]
allowed-callers = ["shop.core.store.Store.*"]

[[tool.heki.write-owners]]
name = "order-note"
targets = ["shop.core.models.Order.note"]
forbidden-writers = ["shop.core.notes.*"]
"#;

const NAMED_STORE: &str = r#"from shop.core.models import Order
from shop.core.payments import pay_back


class Store:
    def pay(self, order: Order) -> None:
        archive(order)
        reopen(order)
        void(order)

    def refund(self, order: Order) -> int:
        set_status(order, "refunded")
        issue_refund(order)
        return total_of(order) + quote(order)


def set_status(order: Order, status: str) -> None:
    order.status = status


def archive(order: Order) -> None:
    order.status = "archived"


def reopen(order: Order) -> None:
    order.status = "open"


def void(order: Order) -> None:
    order.status = "void"


def total_of(order: Order) -> int:
    return order.total


def issue_refund(order: Order) -> None:
    pay_back(1)


def quote(order: Order) -> int:
    return _peek(order)


def _peek(order: Order) -> int:
    return order.total
"#;

const NAMED_VIEWS: &str = r#"from shop.core.models import Order
from shop.core.notes import scribble
from shop.core.store import issue_refund, quote, reopen, set_status, total_of, void


def cancel(order: Order) -> int:
    set_status(order, "cancelled")
    issue_refund(order)
    scribble(order)
    return total_of(order) + quote(order)


def hold(order: Order) -> None:
    reopen(order)
    void(order)


def resume(order: Order) -> None:
    reopen(order)
    void(order)


def drop(order: Order) -> None:
    void(order)
"#;

const NAMED_BATCH: &str = r#"from shop.core.models import Order
from shop.core.store import archive


def bulk(order: Order) -> None:
    archive(order)


def nightly(order: Order) -> None:
    bulk(order)


def weekly(order: Order) -> None:
    bulk(order)
"#;

fn named_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", NAMED_CONFIG)
        .write("shop/__init__.py", "")
        .write("shop/core/__init__.py", "")
        .write("shop/web/__init__.py", "")
        .write(
            "shop/core/models.py",
            "class Order:\n    def __init__(self, total: int) -> None:\n        self.total = total\n        self.status = \"new\"\n        self.note = \"\"\n",
        )
        .write(
            "shop/core/payments.py",
            "def pay_back(amount: int) -> None:\n    print(amount)\n",
        )
        .write(
            "shop/core/notes.py",
            "from shop.core.models import Order\n\n\ndef scribble(order: Order) -> None:\n    order.note = \"seen\"\n",
        )
        .write("shop/core/store.py", NAMED_STORE)
        .write("shop/web/views.py", NAMED_VIEWS)
        .write("shop/web/batch.py", NAMED_BATCH)
        .write(
            "shop/web/worker.py",
            "from shop.core.models import Order\nfrom shop.core.store import void\n\n\ndef purge(order: Order) -> None:\n    void(order)\n",
        );
    p
}

#[test]
fn a_report_made_by_callers_outside_the_owners_names_them() {
    // A helper of the owners is reported once a function outside them calls it. The report names
    // the callers of the helper whose paths of calls start outside the owners (the first two and
    // how many more), at their call of the helper, and lists the calls of such a path as related
    // locations. A `forbidden-*` contract judges the function itself and names none.
    let p = named_project("attribution_named_callers");
    let status = "outside the write owners of `order-status`";
    let total = "outside the read owners of `order-total`";
    assert_eq!(
        reports(&p),
        vec![
            report(
                "shop/core/notes.py",
                5,
                5,
                "MUT201",
                "`scribble` writes `shop.core.models.Order.note` (by attribute) inside the forbidden writers of `order-note`"
            ),
            report(
                "shop/core/store.py",
                18,
                5,
                "MUT201",
                &format!(
                    "`set_status` writes `shop.core.models.Order.status` (by attribute) {status}: called from `shop.web.views.cancel` (line 7), which is not an owner"
                )
            ),
            // `bulk` is the caller on both paths, from `nightly` and from `weekly`.
            report(
                "shop/core/store.py",
                22,
                5,
                "MUT201",
                &format!(
                    "`archive` writes `shop.core.models.Order.status` (by attribute) {status}: called from `shop.web.batch.bulk` (line 6), which is not an owner"
                )
            ),
            report(
                "shop/core/store.py",
                26,
                5,
                "MUT201",
                &format!(
                    "`reopen` writes `shop.core.models.Order.status` (by attribute) {status}: called from `shop.web.views.hold` (line 14) and `shop.web.views.resume` (line 19), which are not owners"
                )
            ),
            report(
                "shop/core/store.py",
                30,
                5,
                "MUT201",
                &format!(
                    "`void` writes `shop.core.models.Order.status` (by attribute) {status}: called from `shop.web.views.drop` (line 24), `shop.web.views.hold` (line 15), and 2 more, which are not owners"
                )
            ),
            report(
                "shop/core/store.py",
                34,
                12,
                "MUT203",
                &format!(
                    "`total_of` reads `shop.core.models.Order.total` (by attribute) {total}: called from `shop.web.views.cancel` (line 10), which is not an owner"
                )
            ),
            report(
                "shop/core/store.py",
                38,
                5,
                "MUT204",
                "`issue_refund` calls `shop.core.payments.pay_back` outside the call owners of `refunds`: called from `shop.web.views.cancel` (line 8), which is not an owner"
            ),
            // The report of the private helper's read at its caller names that caller's callers.
            report(
                "shop/core/store.py",
                42,
                12,
                "MUT203",
                &format!(
                    "`quote` reads `shop.core.models.Order.total` (by attribute) via `shop.core.store._peek` {total}: called from `shop.web.views.cancel` (line 10), which is not an owner"
                )
            ),
        ]
    );
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let related = |qualname: &str| -> Vec<(String, u64, String)> {
        let d = (diags.iter())
            .find(|d| d["qualname"] == qualname)
            .unwrap_or_else(|| panic!("no report of {qualname}: {stdout}"));
        (d["related"].as_array().unwrap().iter())
            .map(|r| {
                (
                    r["path"].as_str().unwrap().replace('\\', "/"),
                    r["line"].as_u64().unwrap(),
                    r["message"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let hop = |path: &str, line: u64, message: &str| (path.to_owned(), line, message.to_owned());
    assert_eq!(
        related("set_status"),
        [hop(
            "shop/web/views.py",
            7,
            "`cancel` calls `shop.core.store.set_status`"
        )]
    );
    assert_eq!(
        related("archive"),
        [
            hop(
                "shop/web/batch.py",
                10,
                "`nightly` calls `shop.web.batch.bulk`"
            ),
            hop(
                "shop/web/batch.py",
                6,
                "`bulk` calls `shop.core.store.archive`"
            ),
        ]
    );
    assert_eq!(
        related("quote"),
        [
            hop(
                "shop/core/store.py",
                42,
                "`quote` calls `shop.core.store._peek`"
            ),
            hop(
                "shop/web/views.py",
                10,
                "`cancel` calls `shop.core.store.quote`"
            ),
        ]
    );
    assert_eq!(related("scribble"), []);
    // A run over the files of the calls shows the reports they cause, also through a caller the
    // message only counts (`purge` in `worker.py`, one of the 2 more of `void`).
    for (touched, shown_at) in [
        ("shop/web/batch.py", "shop/core/store.py:22:5: MUT201"),
        ("shop/web/worker.py", "shop/core/store.py:30:5: MUT201"),
    ] {
        let (code, stdout, stderr) = p.check(&["--touched", touched, "--output-format", "concise"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        let shown: Vec<&str> = (stdout.lines()).filter(|l| l.contains(": MUT")).collect();
        assert_eq!(shown.len(), 1, "{stdout}");
        assert!(shown[0].starts_with(shown_at), "{stdout}");
    }
    // SARIF lists the calls with the places of the contract.
    let (_, stdout, _) = p.check(&["--output-format", "sarif"]);
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    let result = (sarif["runs"][0]["results"].as_array().unwrap().iter())
        .find(|r| {
            r["message"]["text"]
                .as_str()
                .unwrap()
                .starts_with("`set_status`")
        })
        .unwrap();
    let places: Vec<(&str, u64)> = (result["relatedLocations"].as_array().unwrap().iter())
        .map(|l| {
            let at = &l["physicalLocation"];
            (
                at["artifactLocation"]["uri"].as_str().unwrap(),
                at["region"]["startLine"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(places[0], ("shop/web/views.py", 7), "{result:#}");
}

#[test]
fn a_generator_an_owner_hands_back_names_the_caller_iterating_it() {
    // The owner `save` returns the generator of `updates` without running it: its body runs where
    // the generator is iterated, so the report names `export` and not the owner. `feed` hands the
    // generator on too, and is not named.
    let p = Project::new("attribution_named_generator");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "state"
targets = ["pkg.store.Order.status"]
allowed-writers = ["pkg.store.save"]
"#,
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/store.py",
        "from collections.abc import Iterator\n\n\nclass Order:\n    status: int = 0\n\n\ndef updates(o: Order) -> Iterator[Order]:\n    o.status = 1\n    yield o\n\n\ndef save(o: Order) -> Iterator[Order]:\n    return updates(o)\n",
    )
    .write(
        "pkg/views.py",
        "from collections.abc import Iterator\n\nfrom pkg.store import Order, save\n\n\ndef export(o: Order) -> list[Order]:\n    return list(save(o))\n\n\ndef feed(o: Order) -> Iterator[Order]:\n    return save(o)\n",
    );
    assert_eq!(
        reports(&p),
        vec![report(
            "pkg/store.py",
            9,
            5,
            "MUT201",
            "`updates` writes `pkg.store.Order.status` (by attribute) outside the write owners of `state`: called from `pkg.views.export` (line 7), which is not an owner"
        )]
    );
}
