//! Calls whose result is an instance of the class they are handed, or of the type argument of a
//! value they are handed (`session.get(Order, 1)`, `return-type = "$0()"`), end to end through
//! the binary: the contracts judge what the code does to the object, and no exact report rests
//! on its class.

mod common;

use common::Project;
use serde_json::Value;

/// `write-owners` over the attribute the shapes write: `MUT201` where heki knows the object is an
/// `Order`, `MUT205` where it knows no class of it.
const OWNERS: &str = r#"[project]
name = "app"
version = "0"

[[tool.heki.write-owners]]
name = "status"
targets = ["app.models.Order.status"]
unresolved = "report"
allowed-writers = ["app.store.*"]
"#;

/// The reports of `heki check` with `args` on `p`, each as `rule function`, in source order.
fn reports(p: &Project, args: &[&str]) -> Vec<String> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (found.iter())
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap();
            let name = text("qualname").rsplit('.').next().unwrap();
            format!("{} {name}", text("rule_code"))
        })
        .collect()
}

/// The functions of `source` in order, each with the rule that judges the write it holds.
fn judged(p: &Project) -> Vec<(String, String)> {
    let split = |r: String| {
        let (rule, name) = r.split_once(' ').unwrap();
        (name.to_owned(), rule.to_owned())
    };
    (reports(p, &["--select", "MUT201,MUT205"]).into_iter())
        .map(split)
        .collect()
}

/// Asserts that every function of `source` whose name starts with `finds_` writes an `Order`, and
/// that no other one does as far as heki knows.
fn check_shapes(p: &Project, source: &str) {
    p.write("app/views.py", source);
    let judged = judged(p);
    let names = source.lines().filter_map(|line| {
        let line = line.strip_prefix("async ").unwrap_or(line);
        line.strip_prefix("def ")?.split('(').next()
    });
    let wanted: Vec<(String, String)> = names
        .map(|name| {
            let rule = match name.starts_with("finds_") {
                true => "MUT201",
                false => "MUT205",
            };
            (name.to_owned(), rule.to_owned())
        })
        .collect();
    assert_eq!(judged, wanted);
}

const PLAIN_MODELS: &str = r#"class Order:
    def __init__(self) -> None:
        self.status = "new"


class RushOrder(Order):
    pass


class Invoice:
    def __init__(self) -> None:
        self.status = "new"
"#;

/// The rows of a library outside the catalog, and of functions of the project.
const CONFIGURED: &str = r#"
[[tool.heki.ecosystem]]
symbol = "shopdb.Session.get"
return-type = "$0()"

[[tool.heki.ecosystem]]
symbol = "shopdb.Session.rows"
return-type = "shopdb.Rows[$0()]"

[[tool.heki.ecosystem]]
symbol = "shopdb.Session.run"
return-type = "$0~0"

[[tool.heki.ecosystem]]
symbol = "shopdb.Session.attach"
return-type = "$0"

[[tool.heki.ecosystem]]
symbol = "shopdb.Session.class_of"
return-type = "type[$0()]"

[[tool.heki.ecosystem]]
symbol = "shopdb.Rows.first"
return-type = "~0"

[[tool.heki.ecosystem]]
symbol = "shopdb.Rows.sorted"
return-type = "shopdb.Rows[~0]"

[[tool.heki.ecosystem]]
symbol = "shopdb.Rows.all"
return-type = "builtins.list[~0]"

[[tool.heki.ecosystem]]
symbol = "shopdb.find"
return-type = "$model()"

[[tool.heki.ecosystem]]
symbol = "app.repo.load"
return-type = "$cls()"

[[tool.heki.ecosystem]]
symbol = "app.repo.load_later"
return-type = "$1()"

[[tool.heki.ecosystem]]
symbol = "app.repo.Repo.fetch"
return-type = "$cls()"

[[tool.heki.ecosystem]]
symbol = "app.repo.Repo.fetch_by_position"
return-type = "$1()"

[[tool.heki.ecosystem]]
symbol = "app.repo.Repo.fetch_static"
return-type = "$0()"

[[tool.heki.ecosystem]]
symbol = "app.repo.Repo.fetch_by_class"
return-type = "$0()"

[[tool.heki.ecosystem]]
symbol = "app.repo.box"
return-type = "app.repo.Box[$0()]"

[[tool.heki.ecosystem]]
symbol = "app.repo.Box.open"
return-type = "~0"

[[tool.heki.ecosystem]]
symbol = "app.repo.peek"
effects = ["db_query"]
"#;

const REPO: &str = r#"from typing import TypeVar

from app.registry import registry

T = TypeVar("T")


def load(key, *, cls):
    return registry[cls][key]


async def load_later(key, cls):
    return registry[cls][key]


class Repo:
    def fetch(self, key, cls):
        return registry[cls][key]

    def fetch_by_position(self, key, cls):
        return registry[cls][key]

    @staticmethod
    def fetch_static(cls, key):
        return registry[cls][key]

    @classmethod
    def fetch_by_class(cls, model, key):
        return registry[model][key]


class Box:
    def open(self):
        return registry[self]


def box(cls):
    return Box()


def peek(cls: type[T]) -> T:
    return registry[cls][0]


def find(cls: type[T]) -> T:
    return registry[cls][0]


def find_all(cls: type[T]) -> list[T]:
    return registry[cls]


def first(items: list[T]) -> T:
    return items[0]


def rest(items: list[T]) -> list[T]:
    return items[1:]
"#;

const CONFIGURED_SHAPES: &str = r#"import shopdb
from app import repo
from app.models import Invoice, Order, RushOrder
from shopdb import Session


def finds_get(session: Session) -> None:
    session.get(Order, 1).status = "a"


def finds_get_of_a_subclass(session: Session) -> None:
    session.get(RushOrder, 1).status = "a"


def finds_get_past_a_check(session: Session) -> None:
    order = session.get(Order, 1)
    if order is None:
        raise KeyError(1)
    order.status = "a"


def finds_get_of_a_class_parameter(session: Session, cls: type[Order]) -> None:
    session.get(cls, 1).status = "a"


def finds_first(session: Session) -> None:
    session.rows(Order).sorted().first().status = "a"


def finds_all(session: Session) -> None:
    for order in session.rows(Order).all():
        order.status = "a"


def finds_run(session: Session) -> None:
    session.run(session.rows(Order)).status = "a"


def finds_attach(session: Session) -> None:
    session.attach(Order()).status = "a"


def finds_a_keyword() -> None:
    shopdb.find(model=Order).status = "a"


def finds_a_project_function() -> None:
    repo.load(1, cls=Order).status = "a"


async def finds_a_project_coroutine() -> None:
    (await repo.load_later(1, Order)).status = "a"


def finds_a_project_method(orders: repo.Repo) -> None:
    orders.fetch(1, Order).status = "a"


def finds_an_unbound_method(orders: repo.Repo) -> None:
    repo.Repo.fetch(orders, 1, Order).status = "a"


def finds_by_a_position(orders: repo.Repo) -> None:
    orders.fetch_by_position(Invoice, Order).status = "a"


def finds_by_a_position_unbound(orders: repo.Repo) -> None:
    repo.Repo.fetch_by_position(orders, Invoice, Order).status = "a"


def finds_a_static_method() -> None:
    repo.Repo.fetch_static(Order, 1).status = "a"


def finds_a_class_method() -> None:
    repo.Repo.fetch_by_class(Order, 1).status = "a"


def finds_by_the_class_of_the_receiver() -> None:
    repo.box(Order).open().status = "a"


def finds_by_the_signature_of_a_row_of_effects() -> None:
    repo.peek(Order).status = "a"


def finds_a_tuple(session: Session, pairs: list[tuple[Order, int]]) -> None:
    session.run(pairs)[0].status = "a"


def finds_a_stored_result(session: Session) -> None:
    holder = Holder(session)
    holder.order.status = "a"


def of_no_class(session: Session, kind) -> None:
    session.get(kind, 1).status = "a"


def of_an_instance(session: Session) -> None:
    session.get(Order(), 1).status = "a"


def of_an_unpacked_argument(session: Session, *kinds) -> None:
    session.get(*kinds).status = "a"


def of_one_class_or_another(session: Session, flag: bool) -> None:
    session.get(Order if flag else Invoice, 1).status = "a"


def of_a_library_class(session: Session) -> None:
    session.get(shopdb.Model, 1).status = "a"


def of_a_position_for_a_keyword() -> None:
    shopdb.find(Order).status = "a"


def of_no_argument(session: Session) -> None:
    session.get().status = "a"


def of_a_statement_of_none(session: Session, kind) -> None:
    session.run(session.rows(kind)).status = "a"


def finds_of_a_statement_or_none(session: Session, flag: bool) -> None:
    session.run(session.rows(Order) if flag else None).status = "a"


def finds_past_the_guard(session: Session) -> None:
    object.__setattr__(session.get(Order, 1), "status", "a")
"#;

const HOLDER: &str = r#"

class Holder:
    def __init__(self, session: Session) -> None:
        self.order = session.get(Order, 1)
"#;

fn configured(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &format!("{OWNERS}{CONFIGURED}"))
        .write("app/__init__.py", "")
        .write("app/models.py", PLAIN_MODELS)
        .write("app/registry.py", "registry: dict = {}\n")
        .write("app/repo.py", REPO);
    p
}

#[test]
fn a_configured_result_names_an_argument() {
    let p = configured("results_configured");
    check_shapes(&p, &format!("{CONFIGURED_SHAPES}{HOLDER}"));
}

const TUPLES: &str = r#"from collections.abc import Hashable, Sequence
from typing import Protocol, TypeVar

from app.models import Invoice, Order


class Stated(Protocol):
    status: str


T = TypeVar("T")
S = TypeVar("S", bound=Stated)
H = TypeVar("H", bound=Hashable)
E = TypeVar("E", bound=Order | Invoice)


def stated(items: list[S]) -> list[S]:
    return items[1:]


def hashed(items: list[H]) -> list[H]:
    return items[1:]


def either(items: list[E]) -> list[E]:
    return items[1:]


def stated_tuple(items: list[S]) -> tuple[S, ...]:
    return tuple(items)


def frozen(items: Sequence[T]) -> tuple[T, ...]:
    return tuple(items)


def head(items: tuple[T, ...]) -> T:
    return items[0]


def split(
    items: tuple[
        T,
        ...,
    ],
) -> tuple[T, ...,]:
    return items


def pair(items: Sequence[T]) -> tuple[T, int]:
    return items[0], len(items)
"#;

const TUPLE_SHAPES: &str = r#"from app.models import Order
from app.tuples import either, frozen, hashed, head, pair, split, stated, stated_tuple


def finds_an_item_of_the_tuple(orders: list[Order]) -> None:
    frozen(orders)[0].status = "a"


def finds_in_a_loop(orders: list[Order]) -> None:
    for order in frozen(orders):
        order.status = "a"


def finds_the_item_of_a_tuple(orders: tuple[Order, ...]) -> None:
    head(orders).status = "a"


def finds_the_item_of_a_display() -> None:
    head((Order(), Order())).status = "a"


def finds_past_a_trailing_comma(orders: tuple[Order, ...]) -> None:
    split(orders)[0].status = "a"


def finds_what_fits_a_protocol(orders: list[Order]) -> None:
    stated(orders)[0].status = "a"


def finds_what_fits_a_protocol_in_a_tuple(orders: list[Order]) -> None:
    stated_tuple(orders)[0].status = "a"


def finds_what_fits_a_library_protocol(orders: list[Order]) -> None:
    hashed(orders)[0].status = "a"


def finds_one_class_of_a_union(orders: list[Order]) -> None:
    either(orders)[0].status = "a"


def of_unknown_items(orders) -> None:
    frozen(orders)[0].status = "a"


def of_a_tuple_of_two_kinds(orders: list[Order]) -> None:
    pair(orders)[0].status = "a"
"#;

/// A tuple of any length holds one kind of item, as a list does. The class of an argument that
/// only fits the bound of the type variable (a protocol, a union) says more than the bound.
#[test]
fn a_tuple_of_any_length_passes_on_its_items() {
    let p = configured("results_tuples");
    p.write("app/tuples.py", TUPLES);
    check_shapes(&p, TUPLE_SHAPES);
}

const BOUNDED: &str = r#"import time
from collections.abc import Sequence
from typing import TypeVar


class Job:
    def run(self) -> None:
        time.sleep(1)


class Late(Job):
    def run(self) -> None:
        time.sleep(2)


T = TypeVar("T", bound=Job)


def frozen(items: Sequence[T]) -> tuple[T, ...]:
    return tuple(items)


def listed(items: Sequence[T]) -> list[T]:
    return list(items)


async def tuple_of_the_bound(jobs: list[Job]) -> None:
    frozen(jobs)[0].run()


async def list_of_the_bound(jobs: list[Job]) -> None:
    listed(jobs)[0].run()


async def of_unknown_items(jobs) -> None:
    frozen(jobs)[0].run()


async def narrower(jobs: list[Late]) -> None:
    frozen(jobs)[0].run()
"#;

/// The bound of the type variable types the items by itself: an argument that says no more leaves
/// them as certain as it does, and one of a subclass gives a candidate.
#[test]
fn a_bound_types_the_items_an_argument_says_no_more_of() {
    let p = Project::new("results_bounded");
    p.write("pyproject.toml", "[project]\nname = \"app\"\n")
        .write("app/__init__.py", "")
        .write("app/jobs.py", BOUNDED);
    let args = ["--output-format", "json", "--select", "EFF101"];
    let (code, stdout, stderr) = p.check(&args);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let judged: Vec<(&str, &str)> = (found.iter())
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap();
            (text("qualname"), text("certainty"))
        })
        .collect();
    let expected = [
        ("tuple_of_the_bound", "exact"),
        ("list_of_the_bound", "exact"),
        ("of_unknown_items", "exact"),
        ("narrower", "heuristic"),
    ];
    assert_eq!(judged, expected);
}

/// A result of another class writes an attribute the contract does not name: no report.
#[test]
fn a_result_of_another_class_is_no_order() {
    let p = configured("results_other_class");
    let other = CONFIGURED_SHAPES.split("def of_no_class").next().unwrap();
    let other = other
        .replace("Invoice", "int")
        .replace("RushOrder", "Invoice")
        .replace("Order", "Invoice")
        .replace("import int, ", "import ");
    p.write(
        "app/views.py",
        &format!("{other}{}", HOLDER.replace("Order", "Invoice")),
    );
    assert_eq!(judged(&p), []);
}

#[test]
fn a_malformed_result_is_a_configuration_error() {
    for text in [
        "shopdb.Rows[$0()",
        "$",
        "~first",
        "shopdb.Rows]",
        "$0(",
        "$item(foo)",
        "~0junk",
        "$0~",
        "shopdb.Rows[]",
        "$0() | ",
    ] {
        let p = Project::new("results_malformed");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"app\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"shopdb.get\"\nreturn-type = \"{text}\"\n"
            ),
        );
        let (code, stdout, stderr) = p.check(&[]);
        assert_eq!(code, 2, "{stdout}{stderr}");
        assert!(stderr.contains("invalid return-type"), "{stderr}");
        assert!(stderr.contains("a value the call passes"), "{stderr}");
    }
}

const ORM_MODELS: &str = r#"from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column
from sqlmodel import Field, SQLModel


class Base(DeclarativeBase):
    pass


class Order(Base):
    __tablename__ = "orders"
    id: Mapped[int] = mapped_column(primary_key=True)
    status: Mapped[str]


class RushOrder(Order):
    pass


class Invoice(Base):
    __tablename__ = "invoices"
    id: Mapped[int] = mapped_column(primary_key=True)
    status: Mapped[str]


class Hero(SQLModel, table=True):
    id: int = Field(primary_key=True)
    status: str
"#;

fn orm(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", OWNERS)
        .write("app/__init__.py", "")
        .write("app/models.py", ORM_MODELS);
    p
}

/// Every call and chain of calls here ran on SQLAlchemy 2.1.10 with an in-memory SQLite
/// database: those named `finds_` gave an `Order` (`finds_` of a subclass: that subclass), and
/// the others another object, named in their comment.
const SQLALCHEMY_SHAPES: &str = r#"from sqlalchemy import Select, func, select, union_all
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy.orm import Session

from app.models import Invoice, Order, RushOrder


def finds_get(session: Session) -> None:
    session.get(Order, 1).status = "a"


def finds_get_by_keywords(session: Session) -> None:
    session.get(ident=1, entity=Order).status = "a"


def finds_get_one(session: Session) -> None:
    session.get_one(RushOrder, 1).status = "a"


def finds_scalar(session: Session) -> None:
    session.scalar(select(Order).where(Order.id == 1).limit(1)).status = "a"


def finds_scalars_first(session: Session) -> None:
    session.scalars(select(Order).order_by(Order.id)).first().status = "a"


def finds_scalars_unique_all(session: Session) -> None:
    for order in session.scalars(select(Order)).unique().all():
        order.status = "a"


def finds_scalars_item(session: Session) -> None:
    session.scalars(select(Order)).all()[0].status = "a"


def finds_scalars_iterated(session: Session) -> None:
    for order in session.scalars(statement=select(Order).filter_by(id=1)):
        order.status = "a"


def finds_scalars_past_a_column(session: Session) -> None:
    session.scalars(select(Order).add_columns(Order.id)).first().status = "a"


def finds_scalar_of_an_annotated_statement(
    session: Session, orders: Select[tuple[Order, int]]
) -> None:
    session.scalar(orders).status = "a"


def finds_scalars_of_an_annotated_statement(
    session: Session, orders: Select[tuple[Order]]
) -> None:
    session.scalars(orders).first().status = "a"


def finds_scalar_one_of_an_annotated_statement(
    session: Session, orders: Select[tuple[Order, int]]
) -> None:
    session.execute(orders).scalar_one().status = "a"


def finds_the_first_column_by_its_index(session: Session) -> None:
    session.execute(select(Order)).scalars(0).first().status = "a"


def finds_the_first_column_by_its_index_named(session: Session) -> None:
    session.execute(select(Order)).scalars(index=0).first().status = "a"


def finds_scalar_one(session: Session) -> None:
    session.execute(select(Order)).scalar_one().status = "a"


def finds_execute_scalars(session: Session) -> None:
    for order in session.execute(select(Order)).scalars():
        order.status = "a"


def finds_query_first(session: Session) -> None:
    session.query(Order).filter(Order.id == 1).order_by(Order.id).first().status = "a"


def finds_query_get(session: Session) -> None:
    session.query(Order).get(1).status = "a"


def finds_query_all(session: Session) -> None:
    for order in session.query(Order).all():
        order.status = "a"


def finds_query_iterated(session: Session) -> None:
    for order in session.query(Order).filter_by(id=1):
        order.status = "a"


def finds_query_item(session: Session) -> None:
    session.query(Order)[0].status = "a"


async def finds_get_later(session: AsyncSession) -> None:
    order = await session.get(Order, 1)
    order.status = "a"


async def finds_scalar_later(session: AsyncSession) -> None:
    (await session.scalar(select(Order))).status = "a"


async def finds_scalars_later(session: AsyncSession) -> None:
    (await session.scalars(select(Order))).first().status = "a"


async def finds_scalar_one_later(session: AsyncSession) -> None:
    result = await session.execute(select(Order))
    result.scalar_one_or_none().status = "a"


# `int`
def of_a_column(session: Session) -> None:
    session.scalar(select(Order.id)).status = "a"


# The first column, of any class
def of_a_statement_of_any_columns(session: Session, rows: Select[tuple]) -> None:
    session.scalar(rows).status = "a"


# `int`
def of_a_count(session: Session) -> None:
    session.scalar(select(func.count())).status = "a"


# `Row`
def of_a_row(session: Session) -> None:
    session.execute(select(Order)).first().status = "a"


# `Invoice`
def of_the_second_column(session: Session) -> None:
    session.execute(select(Order, Invoice)).scalars(1).first().status = "a"


# `int`
def of_other_columns(session: Session) -> None:
    session.scalars(select(Order).with_only_columns(Order.id)).first().status = "a"


# `int`
def of_a_union(session: Session) -> None:
    session.scalars(union_all(select(Order), select(Order))).first().status = "a"


# `Row`
def of_two_queried_entities(session: Session) -> None:
    session.query(Order, Invoice).first().status = "a"


# `Row`
def of_other_queried_entities(session: Session) -> None:
    session.query(Order).with_entities(Order.id).first().status = "a"


# `Row`
def of_an_added_queried_column(session: Session) -> None:
    session.query(Order).add_columns(Order.id).first().status = "a"
"#;

#[test]
fn a_session_finds_instances_of_the_mapped_class() {
    check_shapes(&orm("results_sqlalchemy"), SQLALCHEMY_SHAPES);
}

/// As [`SQLALCHEMY_SHAPES`], with SQLModel 0.0.51.
const SQLMODEL_SHAPES: &str = r#"import sqlalchemy
from sqlmodel import Session, select
from sqlmodel.ext.asyncio.session import AsyncSession

from app.models import Hero, Order


def finds_exec_first(session: Session) -> None:
    session.exec(select(Hero).where(Hero.id == 1)).first().status = "a"


def finds_exec_iterated(session: Session) -> None:
    for hero in session.exec(select(Hero)):
        hero.status = "a"


def finds_exec_past_a_column(session: Session) -> None:
    session.exec(select(Hero).add_columns(Hero.id)).first().status = "a"


def finds_queried(session: Session) -> None:
    session.query(Hero).filter(Hero.id == 1).first().status = "a"


def finds_get(session: Session) -> None:
    session.get(Hero, 1).status = "a"


def finds_scalars_of_the_first_column(session: Session) -> None:
    session.scalars(select(Hero).add_columns(Hero.id)).first().status = "a"


async def finds_exec_later(session: AsyncSession) -> None:
    (await session.exec(select(Hero))).one().status = "a"


# `Row`
def of_a_statement_of_sqlalchemy(session: Session) -> None:
    session.exec(sqlalchemy.select(Hero)).first().status = "a"


# `Row`
def of_two_entities(session: Session) -> None:
    session.exec(select(Hero, Order)).first().status = "a"


# `Row`
def of_two_queried_entities(session: Session) -> None:
    session.query(Hero, Order).first().status = "a"


# `int`
def of_other_columns(session: Session) -> None:
    session.scalars(select(Hero).with_only_columns(Hero.id)).first().status = "a"
"#;

#[test]
fn a_sqlmodel_session_finds_instances_of_the_model() {
    let p = orm("results_sqlmodel");
    p.write(
        "pyproject.toml",
        &OWNERS.replace("models.Order", "models.Hero"),
    );
    check_shapes(&p, SQLMODEL_SHAPES);
}

/// Methods called on the object a call finds, which make a rule report, exactly where heki knows
/// that the object is a `Job`: `ONE` gives one, `ALL` a list of them, of the class `KIND`.
const JUDGED_BY_DEFAULT: &str = r#"import contextlib

IMPORTS

from app.jobs import Job


async def blocks(session: Session, kind) -> None:
    job = ONE
    job.save()


async def blocks_at_once(session: Session, kind) -> None:
    ONE.save()


async def blocks_on_each(session: Session, kind) -> None:
    for job in ALL:
        job.save()


async def forgets_to_await(session: Session, kind) -> None:
    job = ONE
    job.notify()


def queries_in_a_loop(session: Session, kind, ids: list[int]) -> None:
    job = ONE
    for id in ids:
        job.load(session, id)


async def waits_with_a_lock(session: Session, kind) -> None:
    job = ONE
    with job.lock:
        await job.notify()


def looks_through_a_list(session: Session, kind, names: list[str]) -> list[str]:
    jobs = ALL
    return [name for name in names if name in jobs]


async def closes(session: Session, kind) -> None:
    with contextlib.closing(ONE) as job:
        job.save()


async def reads_the_queue(session: Session, kind) -> None:
    ONE.queue.get()


class Runner:
    def __init__(self) -> None:
        self.job = Job()

    async def runs_its_job(self) -> None:
        self.job.save()


def replaces_a_job(session: Session, kind, other) -> None:
    ONE.job = other
"#;

const JOBS: &str = r#"import queue
import threading
import time
from collections.abc import Sequence
from typing import TypeVar

from sqlalchemy import text
from sqlalchemy.orm import Session

T = TypeVar("T")


class Job:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.queue: queue.Queue[int] = queue.Queue()

    @classmethod
    def another(cls: type[T]) -> T:
        return cls()

    def save(self) -> None:
        time.sleep(1)

    def close(self) -> None:
        time.sleep(1)

    async def notify(self) -> None:
        pass

    def load(self, session: Session, id: int) -> None:
        session.execute(text("select 1"))


class Jobs(list[Job]):
    pass


class Shelf(Sequence):
    def __len__(self) -> int:
        return 1

    def __getitem__(self, place: int) -> Job:
        return Job()
"#;

/// [`JOBS`], its class a model where `views` reads a manager, which finds instances of a model
/// alone.
fn jobs_of(views: &str) -> String {
    match views.contains(".objects.") {
        true => format!(
            "from django.db import models\n{}",
            JOBS.replace("class Job:", "class Job(models.Model):")
        ),
        false => JOBS.to_owned(),
    }
}

/// The exact reports of every rule on [`JUDGED_BY_DEFAULT`] with `filled` in place of its words.
fn exact(filled: &[(&str, &str)]) -> Vec<(String, u64, String)> {
    let views = (filled.iter()).fold(JUDGED_BY_DEFAULT.to_owned(), |text, (word, by)| {
        text.replace(word, by)
    });
    let p = Project::new("results_exact");
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"app\"\n{CONFIGURED}"),
    )
    .write("app/__init__.py", "")
    .write("app/jobs.py", &jobs_of(&views))
    .write("app/repo.py", REPO)
    .write("app/registry.py", "registry: dict = {}\n")
    .write("app/views.py", &views);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "ALL"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (found.iter())
        .filter(|d| d["certainty"] == "exact" && d["path"].as_str().unwrap().ends_with("views.py"))
        .map(|d| {
            let text = |key: &str| d[key].as_str().unwrap().to_owned();
            (
                text("rule_code"),
                d["line"].as_u64().unwrap(),
                text("message"),
            )
        })
        .collect()
}

/// `(imports, ONE, ALL)`, each way the calls find an object of the class `KIND`.
const FINDERS: &[(&str, &str, &str)] = &[
    (
        "from shopdb import Session",
        "session.get(KIND, 1)",
        "session.rows(KIND).all()",
    ),
    (
        "from shopdb import Session",
        "session.class_of(KIND)()",
        "[session.class_of(KIND)()]",
    ),
    (ORM, "session.get(KIND, 1)", "session.query(KIND).all()"),
    (
        ORM,
        "session.scalar(select(KIND))",
        "session.scalars(select(KIND)).all()",
    ),
    (
        ORM,
        "session.query(KIND).filter(kind).first()",
        "session.query(KIND)",
    ),
    (
        ORM,
        "session.execute(select(KIND)).scalar_one()",
        "session.execute(select(KIND)).scalars()",
    ),
    (
        "from sqlmodel import Session, select",
        "session.exec(select(KIND)).one()",
        "session.exec(select(KIND))",
    ),
    (
        "from sqlalchemy.orm import Session",
        "KIND.objects.get(id=1)",
        "KIND.objects.filter(id=1)",
    ),
    (REPOSITORY, "find(KIND)", "find_all(KIND)"),
    (REPOSITORY, "first(find_all(KIND))", "find_all(cls=KIND)"),
];

const REPOSITORY: &str =
    "from sqlalchemy.orm import Session\n\nfrom app.repo import find, find_all, first";

const ORM: &str = "from sqlalchemy import select\nfrom sqlalchemy.orm import Session";

/// The ways an object takes from the call `ONE` that finds it to a call of its method, each in a
/// module of its own, as a rule names a blocking function once per module. The output folds more
/// than ten calls that reach one function.
const WAYS: &[&str] = &[
    "keep(ONE).save()",
    "keep(keep(x=ONE)).save()",
    "keep_twice(ONE).save()",
    "checked(ONE).save()",
    "Holder().keep(ONE).save()",
    "partial(keep, ONE)().save()",
    "(await asyncio.to_thread(keep, ONE)).save()",
    "[keep(ONE)][0].save()",
    "Keeper(session, kind).job.save()",
    "ONE.another().save()",
];

const HELPERS: &str = r#"def keep(x):
    return x


def keep_twice(x):
    return keep(x)


def checked(x):
    if x is None:
        raise KeyError
    return x


class Holder:
    def keep(self, x):
        return x
"#;

/// The certainty of the report on the object `one` finds, for each of [`WAYS`].
fn certainties(imports: &str, one: &str) -> Vec<String> {
    let p = Project::new("results_ways");
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"app\"\n{CONFIGURED}"),
    )
    .write("app/__init__.py", "")
    .write("app/jobs.py", &jobs_of(one))
    .write("app/helpers.py", HELPERS)
    .write("app/repo.py", REPO)
    .write("app/registry.py", "registry: dict = {}\n");
    for (n, way) in WAYS.iter().enumerate() {
        let way = way.replace("ONE", one);
        p.write(
            &format!("app/way{n:02}.py"),
            &format!(
                "import asyncio\nfrom functools import partial\n\n{imports}\n\nfrom app.helpers import Holder, checked, keep, keep_twice\nfrom app.jobs import Job\n\n\nclass Keeper:\n    def __init__(self, session: Session, kind: Job) -> None:\n        self.job = keep({one})\n\n\nasync def way(session: Session, kind: Job) -> None:\n    {way}\n"
            ),
        );
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let text = |d: &Value, key: &str| d[key].as_str().unwrap().to_owned();
    // The call that finds the object waits for the database, with a report of its own.
    let mut of_ways: Vec<_> = (found.iter())
        .filter(|d| text(d, "message").contains("`time.sleep`"))
        .map(|d| (text(d, "path"), text(d, "certainty")))
        .collect();
    of_ways.sort();
    of_ways
        .into_iter()
        .map(|(_, certainty)| certainty)
        .collect()
}

#[test]
fn every_result_named_by_an_argument_stays_heuristic() {
    for (imports, one, all) in FINDERS {
        let calls = [("IMPORTS", *imports), ("ONE", *one), ("ALL", *all)];
        let with = |more: &[(&'static str, &'static str)]| exact(&[&calls[..], more].concat());
        let unknown = with(&[("KIND", "kind")]);
        // The query of a manager itself is exact once heki knows the model it is read from.
        let mut named = with(&[("KIND", "Job")]);
        named.retain(|(.., message)| !message.contains("`django.db.models.Manager.get`"));
        assert_eq!(named, unknown, "{one}");
        // The same calls on an object a parameter declares are exact: the shapes ask the rules.
        let declared = exact(&[
            ("IMPORTS", imports),
            ("kind)", "job: Job, jobs: list[Job])"),
            ("kind,", "job: Job, jobs: list[Job],"),
            ("job = ONE", "pass"),
            ("jobs = ALL", "pass"),
            ("ONE", "job"),
            ("ALL", "jobs"),
        ]);
        let of_a_job = declared
            .iter()
            .filter(|(.., m)| m.contains("app.jobs.Job."));
        assert_eq!(of_a_job.count(), 5, "{declared:#?}");
        let ways = certainties(imports, &one.replace("KIND", "Job"));
        assert_eq!(ways, ["heuristic"; WAYS.len()], "{one}");
    }
    // On an object a parameter declares, the report is exact on each way.
    assert_eq!(certainties(ORM, "kind"), ["exact"; WAYS.len()]);
}

/// An item is no more certain than the object it is read from, also where the class of that
/// object says what its items are.
#[test]
fn an_item_is_as_certain_as_the_object_holding_it() {
    let imports = "from sqlalchemy.orm import Session\n\nfrom app.jobs import Jobs, Shelf\nfrom app.repo import find, first, rest";
    for (one, certainty) in [
        ("first(Jobs())", "heuristic"),
        ("rest(Jobs())[0]", "heuristic"),
        ("first(rest(Jobs()))", "heuristic"),
        ("list(find(Jobs))[0]", "heuristic"),
        ("list(find(Shelf))[0]", "heuristic"),
        ("list(Jobs())[0]", "exact"),
        ("list(Shelf())[0]", "exact"),
    ] {
        assert_eq!(certainties(imports, one), [certainty; WAYS.len()], "{one}");
    }
}

/// A coroutine has a `close()` of its own, which is not the one of the object awaiting it gives.
#[test]
fn a_coroutine_is_not_the_object_awaiting_it_gives() {
    let sqlalchemy =
        "from sqlalchemy import select\nfrom sqlalchemy.ext.asyncio import AsyncSession";
    let sqlmodel =
        "from sqlmodel import select\nfrom sqlmodel.ext.asyncio.session import AsyncSession";
    let mut calls = Vec::new();
    for imports in [sqlalchemy, sqlmodel] {
        for call in ["get(Job, 1)", "get_one(Job, 1)", "scalar(select(Job))"] {
            calls.push((imports, format!("session.{call}")));
        }
    }
    for call in ["aget(id=1)", "afirst()", "alast()", "acreate()"] {
        calls.push((sqlalchemy, format!("Job.objects.{call}")));
        calls.push((sqlalchemy, format!("Job.objects.filter(id=1).{call}")));
    }
    // A row naming a class alone in the awaitable, wherever the call is typed. What a function
    // hands back of it, heki does not follow.
    let held = "import ext\nfrom app.held import Holder, handed, held\nfrom sqlalchemy.ext.asyncio import AsyncSession";
    for call in ["ext.pending()", "held", "handed()", "Holder().job"] {
        calls.push((held, call.to_owned()));
    }
    let p = Project::new("results_coroutines");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[[tool.heki.call-owners]]\nname = \"closes\"\ntargets = [\"app.jobs.Job.close\"]\nallowed-callers = [\"app.jobs.*\"]\n\n[[tool.heki.ecosystem]]\nsymbol = \"ext.pending\"\nreturn-type = \"typing.Awaitable[app.jobs.Job]\"\n",
    )
    .write("app/__init__.py", "")
    .write(
        "app/held.py",
        "import ext\n\nheld = ext.pending()\n\n\ndef handed():\n    return ext.pending()\n\n\nclass Holder:\n    def __init__(self) -> None:\n        self.job = ext.pending()\n",
    )
    .write("app/jobs.py", &jobs_of(".objects."));
    for (imports, call) in calls {
        p.write(
            "app/views.py",
            &format!(
                "{imports}\n\nfrom app.jobs import Job\n\n\nasync def discards(session: AsyncSession) -> None:\n    pending = {call}\n    pending.close()\n\n\nasync def closes(session: AsyncSession) -> None:\n    pending = {call}\n    job = await pending\n    job.close()\n"
            ),
        );
        let found = reports(&p, &["--select", "EFF101", "--ignore", "MUT207"]);
        let closes = ["EFF101 closes", "MUT204 closes"].map(str::to_owned);
        let expected = closes.iter().filter(|_| call != "handed()");
        assert!(found.iter().eq(expected), "{call}: {found:?}");
    }
}

const CLOSED: &str = r#"import contextlib
from contextlib import closing

from app.jobs import find
from app.models import Order


def finds_an_order_to_close() -> None:
    with closing(Order()) as order:
        order.status = "a"


def finds_a_declared_order(order: Order) -> None:
    with contextlib.closing(thing=order) as closed:
        closed.status = "a"


def finds_past_a_name(order: Order) -> None:
    manager = closing(order)
    with manager as closed:
        closed.status = "a"


def of_an_unknown_object(order) -> None:
    with closing(order) as closed:
        closed.status = "a"


def of_an_unknown_result() -> None:
    with closing(find()) as order:
        order.status = "a"
"#;

/// `closing(x)` gives `x` itself to the `with` statement. What the rules that run by default say of
/// that object is heuristic, as a class deriving from `closing` may give another one.
#[test]
fn closing_gives_the_object_it_closes() {
    let p = Project::new("results_closing");
    p.write("pyproject.toml", OWNERS)
        .write("app/__init__.py", "")
        .write("app/models.py", PLAIN_MODELS)
        .write(
            "app/jobs.py",
            "import time\n\n\nclass Job:\n    def close(self) -> None:\n        pass\n\n    def save(self) -> None:\n        time.sleep(1)\n\n\ndef find():\n    return registry[0]\n",
        );
    check_shapes(&p, CLOSED);
    p.write(
        "app/views.py",
        "from contextlib import closing\n\nfrom app.jobs import Job\n\n\nasync def run() -> None:\n    with closing(Job()) as job:\n        job.save()\n",
    );
    let (_, stdout, _) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(found.len(), 1, "{stdout}");
    assert_eq!(found[0]["certainty"], "heuristic", "{stdout}");
    // A client the catalog knows keeps its class.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"app\"\n\n[[tool.heki.call-owners]]\nname = \"commits\"\ntargets = [\"sqlite3.Connection.commit\"]\nallowed-callers = [\"app.jobs.*\"]\n",
    )
    .write(
        "app/views.py",
        "import contextlib\nimport sqlite3\n\n\ndef run(path) -> None:\n    with contextlib.closing(sqlite3.connect(path)) as connection:\n        connection.commit()\n",
    );
    assert_eq!(reports(&p, &["--select", "MUT204"]), ["MUT204 run"]);
}
