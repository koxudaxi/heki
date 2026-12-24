//! The exact tier of `EFF103` over loops whose items heki does not follow: its claim says nothing
//! of the items, so such a loop is an exact report unless one statement for all of its items
//! could save no round trip (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

const HEAD: &str = "import itertools\nimport sqlite3\n\nimport duckdb\nimport more_itertools\nimport app.kinds\nfrom sqlalchemy import select\nfrom sqlalchemy.orm import Session\n\nfrom app import kinds\nfrom app.kinds import Color\n\n\n";

const KINDS: &str = "import enum\n\n\nclass Color(enum.StrEnum):\n    RED = \"r\"\n    BLUE = \"b\"\n\n\nclass Plain:\n    pass\n";

/// Functions that give batches of their items.
const BATCHES: &str = r#"import itertools
from itertools import batched, islice


def chunked(items, size):
    for i in range(0, len(items), size):
        yield items[i : i + size]


def listed(items, size=500):
    """Lists of `size` items."""
    return [items[i : i + size] for i in range(0, len(items), size)]


def appended(items, size):
    out = []
    for i in range(0, len(items), size):
        out.append(items[i : i + size])
    return out


def as_tuple(items, size):
    return tuple(items[i : i + size] for i in range(0, len(items), size))


def by_library(items):
    return batched(items, 500)


def sliced(items, size):
    it = iter(items)
    while chunk := list(islice(it, size)):
        yield chunk


def sliced_later(items):
    it = iter(items)
    while True:
        chunk = tuple(itertools.islice(it, 500))
        if not chunk:
            return
        yield chunk


def bare_slices(items, size):
    it = iter(items)
    for _ in items:
        yield islice(it, size)


def passed_on(items, size):
    yield from batched(items, size)


async def later(items, *, size):
    for i in range(0, len(items), size):
        yield items[i : i + size]


class Chunker:
    def chunks(self, items, size):
        for i in range(0, len(items), size):
            yield items[i : i + size]


if itertools:

    def either(items, size):
        for i in range(0, len(items), size):
            yield items[i : i + size]

else:

    def either(items, size):
        return [items[i : i + size] for i in range(0, len(items), size)]


def by_one(items, size=1):
    for i in range(0, len(items), size):
        yield items[i : i + size]


def capped(items, size):
    total = len(items)
    for i in range(0, total, size):
        yield items[i : min(i + size, total)]


def capped_later(items, size):
    return (items[i : min(len(items), size + i)] for i in range(0, len(items), size))


def renamed_later(items, size=0):
    n = size or 500
    return (items[i : i + n] for i in range(0, len(items), n))


class Sized:
    def __init__(self, rows, size):
        self.rows = rows
        self.size = size

    def chunks(self):
        for i in range(0, len(self.rows), self.size):
            yield self.rows[i : i + self.size]


SIZE = len(itertools.__name__)


def by_constant(items):
    for i in range(0, len(items), SIZE):
        yield items[i : i + SIZE]


def by_a_growing_size(items, size):
    def grow():
        nonlocal size
        size += 1

    items.append(grow)
    for i in range(0, len(items), size):
        yield items[i : i + size]


def spread(*items, size=500):
    for i in range(0, len(items), size):
        yield items[i : i + size]


def of_a_fixed_size(items):
    for i in range(0, len(items), 500):
        yield items[i : i + 500]


def one_of_two(items):
    for i in range(0, len(items), 2):
        yield items[i : i + 1]


def of_another_size(items, size):
    half = size // 2
    for i in range(0, len(items), size):
        yield items[i : i + half]


def heads(items, size):
    for i in range(0, len(items), size):
        yield items[i][:10]


def part_of_each(items, size):
    for i in range(0, len(items), size):
        yield items[i][i : i + size]


def every_other(items, size):
    for i in range(0, len(items), size):
        yield items[i : i + size : 2]


def from_the_start(items, size):
    for i in range(0, len(items), size):
        yield items[0 : i + size]


def around(items, size):
    for i in range(0, len(items), size):
        yield items[i : size + size]


def cut_short(items, size):
    for i in range(0, len(items), size):
        yield items[i : min(i + size, i + 1)]


def up_to(items, size):
    for i in range(0, len(items), size):
        yield items[i:size]


def from_starts(items, starts, size):
    for i in starts:
        yield items[i : i + size]


def by_hand(items, size):
    i = 0
    while i < len(items):
        yield items[i : i + size]
        i += size


def offsets(items, size):
    for i in range(0, len(items), size):
        yield i


def copied(items, size):
    for chunk in batched(items, size):
        yield list(chunk)


def by_keyword(items, size):
    return batched(items, n=size)


def by_unpacked(items, *sizes):
    return batched(items, *sizes)


def every_nth(items, size):
    for i in range(0, len(items), size):
        yield items[i]


def every_nth_listed(items, size):
    return [items[i] for i in range(0, len(items), size)]


def every_nth_later(items, size):
    return (items[i] for i in range(0, len(items), size))


def every_nth_kept(items, size):
    return tuple(items[i] for i in range(0, len(items), size))


def every_nth_appended(items, size):
    out = []
    for i in range(0, len(items), size):
        out.append(items[i])
    return out


def cut_later(items, size):
    if not items:
        return []
    return (items[i : i + size] for i in range(0, len(items), size))


def joined(items, size, lazy):
    if lazy:
        out = (items[i : i + size] for i in range(0, len(items), size))
    else:
        out = [items[i : i + size] for i in range(0, len(items), size)]
    return out


def counted(items, size):
    for chunk in batched(items, size):
        yield len(chunk)


def one_by_library(items):
    yield from batched(items, 1)


def one_by_keyword(items):
    return batched(items, n=1)


def two_steps(items, first, second):
    for i in range(0, len(items), first):
        yield items[i : i + first]
    for i in range(0, len(items), second):
        yield items[i : i + second]


def flattened(items, size):
    for i in range(0, len(items), size):
        for item in items[i : i + size]:
            yield item


def flattened_from(items, size):
    for i in range(0, len(items), size):
        yield from items[i : i + size]


def flattened_list(items, size):
    return [x for i in range(0, len(items), size) for x in items[i : i + size]]


def first_alone(items, size):
    yield items[0]
    for i in range(1, len(items), size):
        yield items[i : i + size]


def one_each(items):
    it = iter(items)
    while chunk := list(islice(it, 1)):
        yield chunk


def skipping(items):
    it = iter(items)
    while chunk := list(islice(it, 0, 500)):
        yield chunk


def looked_up(items, load):
    it = iter(items)
    for item in it:
        yield list(load(item))


def nothing_given(items):
    for _ in items:
        yield


def of_two(items, size):
    if size:
        return items
    return [items[i : i + 500] for i in range(0, len(items), 500)]


def until_short(items, size):
    it = iter(items)
    while True:
        chunk = list(islice(it, size))
        if chunk:
            yield chunk
        else:
            return


def first_of_each(items, size):
    for row in items:
        head = list(islice(row, size))
        if not head:
            break
        yield head


def without_end(items, size):
    it = iter(items)
    for _ in items:
        yield list(islice(it, size))


def from_a_start(items, size):
    it = iter(items)
    while chunk := list(islice(it, 0, size)):
        yield chunk


def taken_one(items):
    it = iter(items)
    while chunk := tuple(islice(it, 1)):
        yield chunk


def sorted_batches(items, size):
    it = iter(items)
    while chunk := sorted(islice(it, size)):
        yield chunk


def distinct(items, size):
    return {items[i] for i in range(0, len(items), size)}


def by_start(items, size):
    return {i: items[i] for i in range(0, len(items), size)}


def mapped(items, size):
    return map(items.__getitem__, range(0, len(items), size))


def filled(items, size):
    out = []
    for i in range(0, len(items), size):
        out.append(items[i : i + size])
    add_all(out, items)
    return out


def extended(items, size):
    out = []
    out.extend(range(0, len(items), size))
    return out


def unpacked(items, size):
    return [*range(0, len(items), size)]


if itertools:

    def twice(items, size):
        for i in range(0, len(items), size):
            yield items[i : i + size]

else:

    def twice(items, size):
        yield from items
"#;

/// The one `EFF103` report of `body` in `app/jobs.py`, with its `open_premises` record.
fn report(body: &str) -> (Value, Value) {
    let p = Project::new("query_loops");
    p.write("app/__init__.py", "")
        .write("app/kinds.py", KINDS)
        .write("app/batches.py", BATCHES)
        .write("app/jobs.py", &format!("{HEAD}{body}"));
    let (code, stdout, _) = p.check(&["--select", "EFF103", "--output-format", "json"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!((code, found.len()), (1, 1), "{body}{stdout}");
    let (_, stdout, _) = p.heki(&["dump-open-premises", "--select", "EFF103", "."]);
    let dumped: Value = serde_json::from_str(&stdout).unwrap();
    (found[0].clone(), dumped["reports"][0].clone())
}

/// `for x in <items>:` in a function of a session and `ids`, running a statement per item.
fn loop_over(items: &str) -> String {
    format!(
        "def run(db: Session, ids: list[int], n: int, load, f) -> None:\n    for x in {items}:\n        db.execute(select(x))\n"
    )
}

const EXECUTE: &str = "sqlalchemy.orm.Session.execute";

/// `body` gives an exact warning that says `message`.
fn shown(body: &str, message: &str) {
    let (d, dumped) = report(body);
    assert_eq!(d["message"], message, "{body}");
    assert_eq!(
        (&d["certainty"], &d["severity"]),
        (&"exact".into(), &"warning".into())
    );
    assert_eq!(dumped["open_conditions"], Value::Array(vec![]), "{body}");
}

/// `body` gives a heuristic report whose claim holds: only the condition is open, for `cause`.
fn kept_out(body: &str, cause: &str) {
    let (d, dumped) = report(body);
    assert_eq!(d["certainty"], "heuristic", "{body}");
    assert_eq!(dumped["open_premises"], Value::Array(vec![]), "{body}");
    let open = &dumped["open_conditions"];
    assert_eq!(
        (&open[0]["condition"], &open[0]["cause"], &open[1]),
        (&"Round trip per item".into(), &cause.into(), &Value::Null),
        "{body}"
    );
}

#[test]
fn a_loop_over_items_heki_does_not_follow_is_exact() {
    let every = format!("every iteration sends a database statement: `{EXECUTE}`");
    for items in [
        "load()",
        "load().rows",
        "enumerate(load())",
        "range(n)",
        "range(n, 0, -1)",
        "kinds.registry()",
        "kinds.Plain.everything",
        "kinds.Plain",
        "[*load()]",
        "[0, *load()]",
        "{f(x) for x in load()}",
        "[x.value for x in load() if x]",
        "ids + load()",
    ] {
        shown(&loop_over(items), &every);
    }
    shown(
        "def run(db: Session, load) -> None:\n    print([db.execute(select(x)) for x in load()])\n",
        &every,
    );
    shown(
        "def run(db: Session, load) -> None:\n    dict(db.execute(select(x)) for x in load())\n",
        &every,
    );
    shown(
        "def run(db: Session, load) -> None:\n    names = {\"a\": 1}\n    names.update(load())\n    for x in names:\n        db.execute(select(x))\n",
        &every,
    );
    // Items heki follows are named, also when a loop inside or around steps through others.
    let over_ids =
        format!("every iteration over parameter `ids` sends a database statement: `{EXECUTE}`");
    shown(&loop_over("ids"), &over_ids);
    shown(
        "def run(db: Session, ids: list[int], load) -> None:\n    for y in load():\n        for x in ids:\n            db.execute(select(x, y))\n",
        &over_ids,
    );
}

#[test]
fn the_message_names_the_call_every_iteration_makes() {
    // The shortest chain ends at `execute`, which only some calls of `find` make.
    let body = "def find(db: Session, i: int, deep: bool) -> object:\n    if deep:\n        return db.execute(select(i))\n    return first(db, i) or 0\n\n\ndef first(db: Session, i: int) -> object:\n    return db.scalar(select(i))\n\n\ndef both(db: Session, i: int, deep: bool) -> object:\n    first(db, i)\n    if deep:\n        return db.execute(select(i))\n    return None\n\n\ndef run(db: Session, deep: bool, load) -> None:\n    for i in load():\n        both(db, i, deep)\n";
    shown(
        body,
        "every iteration sends a database statement: `sqlalchemy.orm.Session.scalar` (through `app.jobs.both`)",
    );
}

#[test]
fn a_statement_some_iterations_leave_out_stays_heuristic() {
    let skip = "        if x:\n            continue\n        db.execute";
    let body = loop_over("load()").replace("        db.execute", skip);
    let (d, dumped) = report(&body);
    assert_eq!(d["certainty"], "heuristic");
    let open = &dumped["open_premises"];
    assert_eq!(
        (&open[0]["premise"], &open[1]),
        (&"Every iteration".into(), &Value::Null)
    );
    assert_eq!(dumped["open_conditions"], Value::Array(vec![]));
}

#[test]
fn a_while_loop_a_batch_and_a_database_in_the_process_are_kept_out() {
    kept_out(
        "def run(db: Session, queue: list[int]) -> None:\n    while queue:\n        db.execute(select(queue.pop()))\n",
        "while-loop",
    );
    for items in [
        "range(0, len(ids), 500)",
        "range(0, n, n)",
        "enumerate(range(0, len(ids), 500))",
        "[ids[i : i + 9] for i in range(0, len(ids), 9)]",
        "itertools.batched(ids, 500)",
        "more_itertools.chunked(ids, 500)",
        "more_itertools.chunked(ids, n=500)",
        "itertools.batched(ids, *load())",
        "more_itertools.chunked(ids, **load())",
        "range(n, 0, -9223372036854775807 - 1)",
    ] {
        kept_out(&loop_over(items), "batches");
    }
    for connection in ["sqlite3.Connection", "duckdb.DuckDBPyConnection"] {
        let body = loop_over("load()").replace("Session", connection);
        kept_out(&body, "database-in-the-process");
        // Over items the data decides, the report stays exact.
        let (d, _) = report(&body.replace("load()", "ids"));
        assert_eq!(d["certainty"], "exact");
    }
    // A step or a size of one is no batch.
    let every = format!("every iteration sends a database statement: `{EXECUTE}`");
    for items in [
        "range(0, n, 1)",
        "itertools.batched(ids, 1)",
        "itertools.batched(ids, n=1)",
    ] {
        shown(&loop_over(items), &every);
    }
}

/// `for x in <items>:` with the module of [`BATCHES`] as `batches`.
fn loop_over_batches(items: &str) -> String {
    format!("from app import batches\n\n\n{}", loop_over(items))
}

/// A project function that gives a batch at a time stands for the `range` with a step it loops
/// over.
#[test]
fn a_helper_giving_batches_is_kept_out() {
    for items in [
        "batches.chunked(ids, 500)",
        "batches.chunked(ids, n)",
        "batches.chunked(ids, size=500)",
        "enumerate(batches.chunked(ids, 500))",
        "batches.listed(ids)",
        "batches.listed(ids, 9)",
        "batches.appended(ids, 500)",
        "batches.by_library(ids)",
        "batches.sliced(ids, 500)",
        "batches.sliced_later(ids)",
        "batches.until_short(ids, 500)",
        "batches.Chunker().chunks(ids, 500)",
        "batches.either(ids, 500)",
        "batches.by_one(ids, 500)",
        "batches.by_keyword(ids, 500)",
        "batches.by_unpacked(ids, 500)",
        "batches.cut_later(ids, 500)",
        "batches.capped(ids, 500)",
        "batches.capped_later(ids, 500)",
        "batches.renamed_later(ids)",
        "batches.Sized(ids, 500).chunks()",
        "batches.by_constant(ids)",
        "batches.of_a_fixed_size(ids)",
        "batches.by_a_growing_size(ids, 500)",
        "batches.spread(1, 6, 7, size=500)",
        "batches.spread(1, *ids)",
        "batches.chunked(ids, *load())",
    ] {
        kept_out(&loop_over_batches(items), "batches");
    }
    let spaced = "def spaced(items, size):\n    for i in range (0, len(items), size):\n        yield items[i : i + size]\n\n\n";
    kept_out(
        &format!("{spaced}{}", loop_over("spaced(ids, 500)")),
        "batches",
    );
    let body = "from sqlalchemy.ext.asyncio import AsyncSession\nfrom app.batches import later\n\n\nasync def run(db: AsyncSession, ids: list[int]) -> None:\n    async for x in later(ids, size=500):\n        await db.execute(select(x))\n";
    kept_out(body, "batches");
}

/// Before Python 3.12 a list comprehension runs in a function of its own.
#[test]
fn a_comprehension_gives_batches_under_every_python() {
    for (python, item, tier) in [
        ("3.11", "items[i : i + size]", "heuristic"),
        ("3.12", "items[i : i + size]", "heuristic"),
        ("3.11", "items[i]", "exact"),
        ("3.12", "items[i]", "exact"),
    ] {
        let p = Project::new("query_loops_python");
        p.write(
            "pyproject.toml",
            &format!("[project]\nname = \"t\"\nrequires-python = \">={python}\"\n"),
        )
        .write("app/__init__.py", "")
        .write(
            "app/batches.py",
            &format!("def chunked(items, size):\n    return [{item} for i in range(0, len(items), size)]\n"),
        )
        .write(
            "app/jobs.py",
            "from sqlalchemy import select\nfrom sqlalchemy.orm import Session\n\nfrom app.batches import chunked\n\n\ndef run(db: Session, ids: list[int]) -> None:\n    for x in chunked(ids, 500):\n        db.execute(select(x))\n",
        );
        let args = ["--select", "EFF103", "--output-format", "json"];
        let (_, stdout, _) = p.check(&args);
        let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        assert_eq!(found[0]["certainty"], tier, "{python} {item} {stdout}");
    }
}

/// Any other form is no batch, also one that holds several items.
#[test]
fn a_helper_giving_anything_else_stays_exact() {
    let every = format!("every iteration sends a database statement: `{EXECUTE}`");
    for items in [
        "batches.chunked(ids, 1)",
        "batches.chunked(ids, size=1)",
        "batches.by_one(ids)",
        "batches.two_steps(ids, 1, 500)",
        "batches.flattened(ids, 500)",
        "batches.flattened_from(ids, 500)",
        "batches.first_alone(ids, 500)",
        "batches.one_each(ids)",
        "batches.skipping(ids)",
        "batches.looked_up(ids, load)",
        "batches.nothing_given(ids)",
        "batches.of_two(ids, n)",
        "batches.twice(ids, 500)",
        "batches.every_nth(ids, 500)",
        "batches.every_nth_listed(ids, 500)",
        "batches.every_nth_later(ids, 500)",
        "batches.every_nth_kept(ids, 500)",
        "batches.every_nth_appended(ids, 500)",
        "batches.counted(ids, 500)",
        "batches.one_by_library(ids)",
        "batches.one_by_keyword(ids)",
        "batches.by_keyword(ids, 1)",
        "batches.as_tuple(ids, 500)",
        "batches.sliced(ids, 1)",
        "batches.bare_slices(ids, 500)",
        "batches.first_of_each(ids, 500)",
        "batches.without_end(ids, 500)",
        "batches.from_a_start(ids, 500)",
        "batches.taken_one(ids)",
        "batches.sorted_batches(ids, 500)",
        "batches.passed_on(ids, 500)",
        "batches.offsets(ids, 500)",
        "batches.copied(ids, 500)",
        "batches.joined(ids, 500, True)",
        "batches.distinct(ids, 500)",
        "batches.by_start(ids, 500)",
        "batches.mapped(ids, 500)",
        "batches.filled(ids, 500)",
        "batches.extended(ids, 500)",
        "batches.unpacked(ids, 500)",
        "batches.spread(*ids, size=1)",
        "batches.one_of_two(ids)",
        "batches.of_another_size(ids, 500)",
        "batches.heads(ids, 500)",
        "batches.part_of_each(ids, 500)",
        "batches.every_other(ids, 500)",
        "batches.from_the_start(ids, 500)",
        "batches.around(ids, 500)",
        "batches.cut_short(ids, 500)",
        "batches.up_to(ids, 500)",
        "batches.from_starts(ids, ids, 500)",
        "batches.by_hand(ids, 500)",
    ] {
        shown(&loop_over_batches(items), &every);
    }
    shown(
        &loop_over_batches("batches.flattened_list(ids, 500)"),
        &every.replace("iteration", "iteration over parameter `ids`"),
    );
    let first = "from itertools import islice\n\n\ndef list(it):\n    return next(it, None)\n\n\ndef one_by_one(items, size):\n    it = iter(items)\n    while row := list(islice(it, size)):\n        yield row\n\n\n";
    shown(
        &format!(
            "{first}{}",
            loop_over("one_by_one(ids, 500)").replace("list[int]", "tuple")
        ),
        &every,
    );
}

#[test]
fn a_loop_over_an_enumeration_runs_as_often_as_the_code_says() {
    for items in [
        "Color",
        "kinds.Color",
        "list(Color)",
        "sorted(kinds.Color)",
        "range(len(Color))",
        "range(len(kinds.Color))",
        "[c.value for c in Color]",
        "{c.value: c for c in Color}",
        "{c: 1 for c in Color if c.value}.items()",
        "{c.value for c in Color}",
        "[c.value for c in Color if c.value]",
        "set(Color)",
        "app.kinds.Color",
        "range(40)",
        "ids[:100]",
    ] {
        kept_out(&loop_over(items), "fixed-by-the-code");
    }
    for comprehension in [
        "[db.execute(select(x)) for x in Color]",
        "dict(db.execute(select(x)) for x in Color)",
    ] {
        kept_out(
            &format!("def run(db: Session) -> None:\n    print({comprehension})\n"),
            "fixed-by-the-code",
        );
    }
    kept_out(
        "def run(db: Session) -> None:\n    from app.kinds import Color as Local\n\n    for x in Local:\n        db.execute(select(x))\n",
        "fixed-by-the-code",
    );
    // A loop that only retries inside one over the data adds no loop the data sizes.
    let retry = "def run(db: Session, n: int, queue: list[int]) -> None:\n    while queue:\n        queue.pop()\n        for _ in range(n):\n            try:\n                db.execute(select(1))\n                break\n            except ValueError:\n                pass\n";
    let (d, _) = report(retry);
    assert_eq!(d["certainty"], "heuristic");
}
