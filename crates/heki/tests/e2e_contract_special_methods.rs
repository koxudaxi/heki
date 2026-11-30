//! The special methods an operation runs on an instance of a project class (`bool(x)`,
//! `len(x)`, comparisons, `in`, iteration, subscripts, `with`) are calls of them for the
//! contracts that follow calls, end to end through the real binary. Python looks the method up
//! on the class, so a value stored on the instance, a class object, and a value of unknown class
//! add no call, and a fallback (`__len__` for a truth test, `__iter__` for `in`) runs only when
//! the class has no earlier method.

mod common;

use common::Project;
use serde_json::Value;

const CORE: &str = r#"class Base:
    def __init__(self, records):
        self.records = records
        self.other = []


class Resolver(Base):
    def __len__(self):
        return len(self.records)


class Quiet(Resolver):
    def __len__(self):
        return 0


class Truthy(Base):
    def __bool__(self):
        return bool(self.other)

    def __len__(self):
        return len(self.records)


class Key(Base):
    def __eq__(self, other):
        return self.records == other

    def __lt__(self, other):
        return self.other < other

    def __gt__(self, other):
        return self.records > other

    __hash__ = None


class Box(Base):
    def __contains__(self, item):
        return item in self.records

    def __getitem__(self, key):
        return self.records[key]

    def __setitem__(self, key, value):
        self.other.append((key, value))

    def __delitem__(self, key):
        del self.records[key]

    def __hash__(self):
        return hash(len(self.records))


class Rows(Base):
    def __iter__(self):
        yield from self.records


class Cursor(Base):
    def __iter__(self):
        return self

    def __next__(self):
        return self.records.pop()


class Opened(Base):
    def __enter__(self):
        return self.records

    def __exit__(self, *exc):
        return None


class Closed(Base):
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.records.clear()


class Plain(Base):
    def __len__(self):
        return len(self.other)

    def __eq__(self, other):
        return self.other == other

    def __getitem__(self, key):
        return self.other[key]

    def __iter__(self):
        return iter(self.other)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return None

    __hash__ = None


class Held(Base):
    def __init__(self, records):
        super().__init__(records)
        self.__len__ = self.count

    def count(self):
        return len(self.records)


class Listed(Base, list):
    def __init__(self, records):
        Base.__init__(self, records)

    def __iter__(self):
        return iter(self.records)


class Guarded(Base):
    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, tb):
        if exc_type is None:
            self.records.clear()
        return False


class Fresh(Base):
    def __iter__(self):
        return Fresh(list(self.other))

    def __next__(self):
        return self.other.pop()


class Ticker(Base):
    def __iter__(self):
        return self

    def __next__(self):
        raise StopIteration


class Counted(Ticker):
    def __next__(self):
        return self.records.pop()


class Logged(Base):
    def __setitem__(self, key, value):
        return None


def store(key, value):
    value.other.append(key)


class Stored:
    __setitem__ = staticmethod(store)


class Parser:
    def __init__(self, resolver: Resolver):
        self.resolver = resolver
"#;

const SITE: &str = r#"from pkg.core import (
    Base,
    Box,
    Closed,
    Cursor,
    Fresh,
    Guarded,
    Held,
    Key,
    Listed,
    Logged,
    Opened,
    Parser,
    Plain,
    Quiet,
    Resolver,
    Rows,
    Stored,
    Ticker,
    Truthy,
)


def gate(parser: Parser) -> bool:
    return bool(parser.resolver)


def sized(r: Resolver) -> int:
    return len(r)


def tested(r: Resolver) -> int:
    if r:
        return 1
    return 0


def negated(r: Resolver) -> bool:
    return not r


def truthy(t: Truthy) -> bool:
    return bool(t)


def equal(k: Key) -> bool:
    return k == 3


def unequal(k: Key) -> bool:
    return k != 3


def reflected(k: Key) -> bool:
    return 5 < k


def ordered(k: Key) -> bool:
    return k < 5


def contains(b: Box, item) -> bool:
    return item in b


def contains_by_iteration(rows: Rows, item) -> bool:
    return item in rows


def item(b: Box, key):
    return b[key]


def stored(b: Box, key, value) -> None:
    b[key] = value


def deleted(b: Box, key) -> None:
    del b[key]


def looped(rows: Rows) -> int:
    n = 0
    for _ in rows:
        n += 1
    return n


def comprehended(rows: Rows) -> list:
    return [r for r in rows]


def consumed(rows: Rows) -> list:
    return list(rows)


def stepped(cursor: Cursor) -> list:
    out = []
    for r in cursor:
        out.append(r)
    return out


def entered(o: Opened) -> None:
    with o:
        pass


def exited(c: Closed) -> None:
    with c:
        pass


def plain(p: Plain, key) -> list:
    with p:
        found = [len(p), p == 1, p[key]]
        for x in p:
            found.append(x)
    return found


def overridden(q: Quiet) -> int:
    return len(q)


def overridden_by_name(q: Quiet) -> int:
    return q.__len__()


def either(v: Truthy | Resolver) -> bool:
    return bool(v)


def header(r: Resolver) -> None:
    for _ in [r]:
        pass


def left_wins(k: Key, p: Plain) -> bool:
    return p == k


def needle(b: Box, items: list) -> bool:
    return b in items


def guarded(g: Guarded) -> None:
    with g:
        pass


def held(h: Held) -> bool:
    return bool(h)


def class_object() -> bool:
    return bool(Resolver)


def unknown(value) -> int:
    return len(value)


def listed(values: Listed, item) -> bool:
    return item in values


def ticked() -> None:
    for _ in Ticker([]):
        pass


def renewed(fresh: Fresh) -> list:
    out = []
    for r in fresh:
        out.append(r)
    return out


def put(x: Logged | Stored, m: Base) -> None:
    x[0] = m


def put_reversed(x: Stored | Logged, m: Base) -> None:
    x[0] = m
"#;

/// The rule codes and the functions of `pkg/site.py` holding each report of `p`.
fn reported(p: &Project) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let lines: Vec<&str> = SITE.lines().collect();
    let function = |line: usize| {
        lines[..line]
            .iter()
            .rev()
            .find_map(|l| l.strip_prefix("def "))
            .and_then(|l| l.split('(').next())
            .unwrap_or("<module>")
            .to_owned()
    };
    let mut out: Vec<(String, String)> = diags
        .iter()
        .filter(|d| d["path"].as_str().unwrap().replace('\\', "/") == "pkg/site.py")
        .map(|d| {
            let line = usize::try_from(d["line"].as_u64().unwrap()).unwrap();
            (d["rule_code"].as_str().unwrap().to_owned(), function(line))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn project(name: &str, contract: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{contract}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core.py", CORE)
    .write("pkg/site.py", SITE);
    p
}

fn expected(code: &str, functions: &[&str]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = functions
        .iter()
        .map(|f| (code.to_owned(), (*f).to_owned()))
        .collect();
    out.sort();
    out
}

#[test]
fn an_effect_boundary_follows_the_special_methods_operations_run() {
    let p = project(
        "special_methods_boundary",
        "[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.site\"]\nforbid = [\"reads-targets\"]\nread-targets = [\"Base.records\"]\n",
    );
    assert_eq!(
        reported(&p),
        expected(
            "EFF201",
            &[
                "gate",
                "sized",
                "tested",
                "negated",
                "equal",
                "unequal",
                "reflected",
                "contains",
                "contains_by_iteration",
                "item",
                "deleted",
                "looped",
                "comprehended",
                "consumed",
                "stepped",
                "entered",
                "exited",
                "either",
                "guarded",
            ]
        )
    );
}

#[test]
fn a_call_owners_contract_counts_a_special_method_an_operation_runs() {
    let p = project(
        "special_methods_call_owners",
        "[tool.heki.lint]\nselect = [\"MUT204\"]\n\n[[tool.heki.call-owners]]\nname = \"sizes\"\ntargets = [\"pkg.core.Resolver.__len__\"]\nallowed-callers = [\"pkg.core:*\"]\nsubclasses = false\n",
    );
    // `len(q)` counts as `q.__len__()` does: `call-owners` matches a call of a subclass's
    // override of the target as a call of the target. A value that may be either of two
    // classes runs the method each class has.
    assert_eq!(
        reported(&p),
        expected(
            "MUT204",
            &[
                "either",
                "gate",
                "negated",
                "overridden",
                "overridden_by_name",
                "sized",
                "tested",
            ]
        )
    );
}

#[test]
fn a_special_method_binds_the_receiver_its_class_gives_it() {
    let p = project(
        "special_methods_receivers",
        "[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"keeps\"\nscopes = [\"pkg.site.stepped\", \"pkg.site.renewed\", \"pkg.site.put\", \"pkg.site.put_reversed\"]\nforbid = [\"mutates-params\"]\n",
    );
    // `Cursor.__iter__` returns `self`, so its `__next__` changes the parameter; the iterator
    // `Fresh.__iter__` returns is a new object, so its `__next__` changes no parameter.
    // `x[0] = m` stores `m` through `store`, which `Stored` assigns as a `staticmethod` taking
    // no receiver, whichever class of the union comes first.
    assert_eq!(
        reported(&p),
        expected("EFF201", &["put", "put_reversed", "stepped"])
    );
}
