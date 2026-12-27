//! `EFF126` (`relation-query-per-row`) end to end: loops over the rows of a query that read
//! relations of each row, reported at the loop, or at the call that loops.

mod common;

use common::{Project, check_tiers};

const MODELS: &str = "\
from __future__ import annotations

from sqlalchemy import ForeignKey
from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column, relationship


class Base(DeclarativeBase):
    pass


class Customer(Base):
    __tablename__ = \"customer\"
    id: Mapped[int] = mapped_column(primary_key=True)
    name: Mapped[str]
    orders: Mapped[list[Order]] = relationship(back_populates=\"customer\")


class Order(Base):
    __tablename__ = \"order\"
    id: Mapped[int] = mapped_column(primary_key=True)
    customer_id: Mapped[int] = mapped_column(ForeignKey(\"customer.id\"))
    customer: Mapped[Customer] = relationship(back_populates=\"orders\")
    seller: Mapped[Customer] = relationship()
    items: Mapped[list[Item]] = relationship(back_populates=\"order\")
    notes: Mapped[list[Note]] = relationship(lazy=\"selectin\")
    marks: Mapped[list[Note]] = relationship(lazy=\"select\")

    @staticmethod
    def compared(other):
        print(other.items)

    @classmethod
    def named(cls, other):
        print(cls.marks, other.id)


class Item(Base):
    __tablename__ = \"item\"
    id: Mapped[int] = mapped_column(primary_key=True)
    order: Mapped[Order] = relationship(back_populates=\"items\")
    tags: Mapped[list[Note]] = relationship()


class Note(Base):
    __tablename__ = \"note\"
    id: Mapped[int] = mapped_column(primary_key=True)
    text: Mapped[str]
    author: Mapped[Customer] = relationship()
";

fn check(name: &str, files: &[(&str, &str)]) {
    let mut all = vec![("app/models.py", MODELS)];
    all.extend(files);
    check_tiers(name, "EFF126", &all);
}

/// The loop reads the relation itself, whichever way the query gives its rows.
#[test]
fn read_in_the_loop() {
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session, joinedload, load_only, selectinload

from app.models import Customer, Item, Order


def scalars(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        print(len(order.items))


def rows_kept(session: Session):
    stmt = select(Order).where(Order.id > 5).order_by(Order.id)
    orders = session.execute(stmt).scalars().all()
    for i, order in enumerate(orders):  # heuristic EFF126
        print(i, order.marks)


def legacy_query(session: Session):
    for order in session.query(Order).filter(Order.id > 5).all():  # heuristic EFF126
        print(order.items)


def session_without_a_type(session):
    for order in session.query(Order).order_by(Order.id):  # heuristic EFF126
        print(order.items)


def columns_of_the_rows(session):
    for order in session.query(Order).with_entities(Order.items, Order.customer):
        print(order.items, order.customer)


def two_objects_a_row(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        print(order.customer.name, order.seller.name)


def in_a_comprehension(session: Session):
    return [len(order.items) for order in session.scalars(select(Order))]  # heuristic EFF126


def in_a_generator(session: Session):
    return sum(len(order.items) for order in session.scalars(select(Order)))  # heuristic EFF126


def below_one_row(session: Session, customer_id: int):
    customer = session.get(Customer, customer_id)
    for order in customer.orders:  # heuristic EFF126
        print(order.items)


def of_both_loops_the_first(session: Session):
    orders = session.scalars(select(Order)).all()
    for order in orders:  # heuristic EFF126
        print(order.marks)
    for order in orders:
        print(order.items)


def refreshed_for_another(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        session.refresh(order, [\"items\"])
        print(order.items, order.marks)


def refreshed_by_keyword(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        session.refresh(order, attribute_names=[\"items\"])
        print(order.items, order.marks)


def below_a_limited_row(session: Session):
    order = session.scalars(select(Order).limit(1)).one()
    for item in order.items:  # heuristic EFF126
        print(item.tags)


def below_a_loaded_relation(session: Session):
    stmt = select(Order).options(selectinload(Order.items))
    for order in session.scalars(stmt):  # heuristic EFF126
        for item in order.items:
            print(item.tags)
";
    check("eff126_read_in_the_loop", &[("app/use.py", used)]);
}

/// A function called with a row, or with all of them, reads the relation, and another makes the query.
#[test]
fn read_through_calls() {
    let repository = "\
from sqlalchemy import select
from sqlalchemy.orm import Session, joinedload, load_only, selectinload

from app.models import Customer, Item, Order


class Orders:
    def __init__(self, session: Session) -> None:
        self.session = session

    def recent(self) -> list[Order]:
        return list(self.session.scalars(select(Order)).all())

    def with_items(self) -> list[Order]:
        return list(self.session.scalars(select(Order).options(selectinload(Order.items))))

    def as_the_loaders_say(self) -> list[Order]:
        stmt = select(Order).options(*self.loaders())
        return list(self.session.scalars(stmt).all())

    def loaders(self):
        return [selectinload(Order.items), joinedload(Order.customer)]
";
    let views = "\
from app.models import Item, Order


def item_view(item: Item) -> dict:
    return {\"id\": item.id, \"tags\": [tag.text for tag in item.tags]}


def order_view(order) -> dict:
    return {\"id\": order.id, \"items\": [item.id for item in order.items]}


def orders_of_author(note) -> int:
    return len(note.author.orders)


def all_views(orders) -> list[dict]:
    return [order_view(order) for order in orders]
";
    let service = "\
from app.repository import Orders
from app.views import all_views, item_view, order_view, orders_of_author


def each_row(orders: Orders):
    out = []
    for order in orders.recent():  # heuristic EFF126
        out.append(order_view(order))
    return out


def all_rows(orders: Orders):
    return all_views(orders.recent())  # heuristic EFF126


def loaded(orders: Orders):
    return all_views(orders.with_items())


def loaded_by_a_helper(orders: Orders):
    return all_views(orders.as_the_loaders_say())


def loaded_but_what_is_below(orders: Orders):
    for order in orders.with_items():  # heuristic EFF126
        for item in order.items:
            print(item_view(item))


def below_three_relations(orders: Orders):
    for order in orders.recent():  # heuristic EFF126
        for item in order.items:
            for tag in item.tags:
                print(orders_of_author(tag))
";
    check(
        "eff126_read_through_calls",
        &[
            ("app/repository.py", repository),
            ("app/views.py", views),
            ("app/service.py", service),
        ],
    );
}

/// The query, or its keyword arguments, loaded the relation, or may have: on some path, by an option
/// that a parameter gives, or by the relation itself.
#[test]
fn loaded_with_the_query() {
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session, joinedload, load_only, selectinload

from app.models import Customer, Item, Order


def with_an_option(session: Session):
    for order in session.scalars(select(Order).options(selectinload(Order.items))):
        print(order.items)


def through_a_result(session):
    stmt = select(Order).options(selectinload(Order.items))
    result = session.execute(stmt.where(Order.id > 5))
    for order in result.scalars().all():
        print(order.items)


def nested_options(session: Session):
    option = selectinload(Order.items).selectinload(Item.tags)
    for order in session.scalars(select(Order).options(load_only(Order.id), option)):
        for item in order.items:
            print(item.tags)


def of_a_keyword(session: Session):
    order = session.get(Order, 1, options=[joinedload(Order.items).selectinload(Item.tags)])
    for item in order.items:
        print(item.tags)


def on_one_path(session: Session, items: bool):
    stmt = select(Order)
    if items:
        stmt = stmt.options(selectinload(Order.items))
    for order in session.scalars(stmt):
        print(order.items)


def options_of_a_caller(session: Session, options: list):
    for order in session.scalars(select(Order).options(*options)):
        print(order.items)


def relation_of_a_caller(session: Session, relation):
    for order in session.scalars(select(Order).options(selectinload(relation))):
        print(order.items)


def beside_an_unknown_option(session: Session, option):
    options = [joinedload(Order.seller), option]
    for order in session.scalars(select(Order).options(*options)):
        print(order.items)


def items_loaded():
    return selectinload(Order.items)


def beside_the_option_of_a_function(session: Session):
    options = [joinedload(Order.seller), items_loaded()]
    for order in session.scalars(select(Order).options(*options)):
        print(order.items)


def option_added(session: Session, items: bool):
    options = [joinedload(Order.seller)]
    if items:
        options.append(selectinload(Order.items))
    for order in session.scalars(select(Order).options(*options)):
        print(order.items)


def options_of_one_path(options: list | None):
    if options is None:
        return [joinedload(Order.seller)]
    return options


def options_of_a_function(session: Session, options: list | None):
    for order in session.scalars(select(Order).options(*options_of_one_path(options))):
        print(order.items)


def of_two_known_options(session: Session):
    options = [joinedload(Order.seller), joinedload(Order.customer)]
    for order in session.scalars(select(Order).options(*options)):  # heuristic EFF126
        print(order.items)


def by_the_relation(session: Session):
    for order in session.scalars(select(Order)):
        print(order.notes)


def the_way_back(session: Session):
    order = session.get(Order, 1)
    for item in order.items:
        print(item.order.customer, item.order.seller)


def loaded_again(session: Session):
    for order in session.scalars(select(Order)):
        session.refresh(order, [\"items\"])
        print(order.items)


def stored_before(session: Session, items: dict):
    for order in session.scalars(select(Order)):
        order.items = items[order.id]
        print(order.items)


def one_object_a_row(session: Session):
    for order in session.scalars(select(Order)):
        print(order.customer.name)
";
    check("eff126_loaded_with_the_query", &[("app/use.py", used)]);
}

/// The read does not run once per row of a query: the code fixes how many there are, the loop ends
/// after it, or the call decides a test against it.
#[test]
fn not_on_every_row() {
    let views = "\
from enum import Enum

from app.models import Customer, Item, Order


class Scope(Enum):
    ITEMS = 1


def scoped_view(order: Order, scope: Scope | None = None) -> list:
    if scope == Scope.ITEMS:
        return [item.id for item in order.items]
    return []


def order_view(order: Order, with_items: bool = False) -> dict:
    out = {\"id\": order.id}
    if with_items:
        out[\"items\"] = [item.id for item in order.items]
    return out


def rows_view(rows) -> None:
    for row in rows:
        print(row.items)


def lines(order: Order):
    yield len(order.items)


async def shown(order: Order) -> None:
    print(order.items)


def page_view(order: Order, with_items: bool = False) -> dict:
    return {\"page\": 1, \"order\": order_view(order, with_items)}


def any_view(row) -> list:
    if isinstance(row, Order):
        return [item.id for item in row.items]
    return []
";
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session, joinedload, load_only, selectinload

from app.models import Customer, Item, Order
from app.views import any_view, lines, order_view, page_view, rows_view, scoped_view, shown


def one_row(session: Session):
    order = session.get(Order, 1)
    for each in [order]:
        print(each.items)


def ends_the_loop(session: Session):
    for order in session.scalars(select(Order)):
        if order.id > 5:
            raise ValueError(order.items)


def without_items(session: Session):
    return [order_view(order) for order in session.scalars(select(Order))]


def with_items(session: Session):
    return [
        order_view(order, with_items=True)
        for order in session.scalars(select(Order))  # heuristic EFF126
    ]


def pages(session: Session):
    return [page_view(order) for order in session.scalars(select(Order))]


def pages_with_items(session: Session):
    orders = session.scalars(select(Order))
    return [page_view(order, with_items=True) for order in orders]  # heuristic EFF126


def of_all_rows(session: Session):
    rows_view(session.scalars(select(Order)).all())  # heuristic EFF126


def of_the_first_row(session: Session):
    rows_view(session.scalars(select(Order)).all()[:1])


def of_a_display(session: Session):
    rows_view((session.get(Order, 1),))
    rows_view([session.get(Order, 2)])


def of_one_row_at_most(session: Session):
    stmt = select(Order).where(Order.id > 5).limit(1)
    for order in session.scalars(stmt):
        print(order.items)
    rows_view(session.scalars(stmt))


def of_a_page(session: Session, size: int):
    for order in session.scalars(select(Order).limit(size)):  # heuristic EFF126
        print(order.items)


def never_iterated(session: Session):
    for order in session.scalars(select(Order)):
        lines(order)


def never_used(session: Session):
    lengths = (len(order.items) for order in session.scalars(select(Order)))


def of_a_static_method(session: Session, other: Order):
    for order in session.scalars(select(Order)):
        order.compared(other)
        order.named(other)


def iterated(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        print(list(lines(order)))


async def never_awaited(session: Session):
    for order in session.scalars(select(Order)):
        shown(order)


async def awaited(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        await shown(order)


def of_another_class(session: Session):
    return [any_view(customer) for customer in session.scalars(select(Customer))]


# heki does not compare an argument with a member of an enum: this loop reads no relation.
def of_no_scope(session: Session):
    return [scoped_view(order) for order in session.scalars(select(Order))]  # heuristic EFF126
";
    check(
        "eff126_not_on_every_row",
        &[("app/views.py", views), ("app/use.py", used)],
    );
}

/// The managers of Django: `all()` gives what `prefetch_related` loaded, and any other method is a
/// query of its own, which `EFF103` reports.
#[test]
fn django() {
    let models = "\
from django.db import models


class Customer(models.Model):
    name = models.TextField()


class Tag(models.Model):
    pass


class Orders(models.Manager):
    def recent(self):
        return self.filter(id__gt=5)


class Order(models.Model):
    customer = models.ForeignKey(Customer, on_delete=models.CASCADE)
    seller = models.ForeignKey(Customer, related_name=\"sold\", on_delete=models.CASCADE)
    tags = models.ManyToManyField(Tag)

    objects = Orders()


class Items(models.QuerySet):
    def with_orders(self):
        return self.select_related(\"order__customer\", \"order__seller\")


class Item(models.Model):
    order = models.ForeignKey(Order, related_name=\"items\", on_delete=models.CASCADE)
    buyer = models.ForeignKey(Customer, related_name=\"items\", on_delete=models.CASCADE)

    objects = Items.as_manager()
";
    let used = "\
from django.db.models import Prefetch, prefetch_related_objects

from app.models import Customer, Item, Order


def tags_of(order):
    return list(order.tags.all())


def collection():
    for order in Order.objects.filter(id__gt=5):  # heuristic EFF126
        print(list(order.items.all()))


def two_objects_a_row():
    for order in Order.objects.all():  # heuristic EFF126
        print(order.customer.name, order.seller.name)


def one_of_two_selected():
    for order in Order.objects.select_related(\"customer\"):
        print(order.customer.name, order.seller.name)


def every_key_selected():
    for order in Order.objects.select_related():
        print(order.customer.name, order.seller.name)


def of_a_method_of_the_manager():
    for order in Order.objects.recent():  # heuristic EFF126
        print(tags_of(order))


def prefetched():
    for order in Order.objects.prefetch_related(\"items\", Prefetch(\"tags\")):
        print(list(order.items.all()), list(order.tags.all()))


def loaded_by_the_query_of_a_prefetch():
    items = Item.objects.select_related(\"order__customer\", \"order__seller\")
    for customer in Customer.objects.prefetch_related(Prefetch(\"items\", queryset=items)):
        for item in customer.items.all():
            print(item.order.customer, item.order.seller)


def counted_and_first():
    for order in Order.objects.all():  # heuristic EFF126
        tags = order.tags.all()
        print(len(tags), order.items.all()[0])


def parts_of_one_query():
    items = Item.objects.none()
    for customer in Customer.objects.all():
        items = items | items_of(customer)
    return items


def items_of(customer):
    items = customer.items.all()
    for order in customer.sold.filter(id__gt=5):
        items = items | order.items.all()
    return items


def handed_to_what_may_not_take_them(reader):
    for order in Order.objects.all():
        reader(order.id, existing=order.items.all())


def query_of_what_a_manager_has():
    for order in Order.objects.all():
        print(order.items.all().order_by(\"id\"), order.tags.all().count())


def beside_another_query():
    known = Order.objects.filter(id__gt=5)
    for customer in Customer.objects.exclude(order__in=known):
        print(customer.customer, customer.seller, tags_of(customer))


def selected_below():
    for item in Item.objects.select_related(\"order__customer\", \"order__seller\"):
        print(item.order.customer.name, item.order.seller.name)


def loaded_by_a_method_of_the_query():
    for item in Item.objects.filter(id__gt=5).with_orders():
        print(item.order.customer.name, item.order.seller.name)


def slices_kept():
    kept = []
    for order in Order.objects.all():
        kept.append(order.items.all()[:20])
    return len(kept)


def slices_taken():
    for order in Order.objects.all():  # heuristic EFF126
        for item in order.items.all()[:20]:
            print(item)


def of_no_rows():
    for order in Order.objects.none():
        print(tags_of(order))


def none_on_one_path(ids):
    orders = Order.objects.none()
    if ids:
        orders = Order.objects.filter(id__in=ids)
    for order in orders:  # heuristic EFF126
        print(tags_of(order))


def query_of_its_own():
    for order in Order.objects.all():
        print(order.items.filter(id__gt=5))


def below_a_query_of_its_own(customer: Customer):
    for order in customer.order_set.filter(id__gt=5).order_by(\"id\"):  # heuristic EFF126
        print(tags_of(order))


def led_from_there(order: Order):
    for item in order.items.order_by(\"id\"):
        print(item.order.customer, item.order.seller)


def loaded_into_the_rows():
    orders = Order.objects.filter(id__gt=5)
    prefetch_related_objects(orders, \"tags\")
    return [tags_of(order) for order in orders]


def without_the_rows():
    for order in Order.objects.values_list(\"customer\", \"seller\", named=True):
        print(order.customer, order.seller)
    for values in Order.objects.values():
        print(tags_of(values))


def made_from_objects(orders: list[Order]):
    for order in Order.objects.bulk_create(orders):
        print(order.customer, order.seller)
";
    check_tiers(
        "eff126_django",
        "EFF126",
        &[("app/models.py", models), ("app/use.py", used)],
    );
}

/// Each model of Flask-SQLAlchemy has a query of its rows.
#[test]
fn flask_sqlalchemy() {
    let models = "\
from flask_sqlalchemy import SQLAlchemy

db = SQLAlchemy()


class User(db.Model):
    id = db.Column(db.Integer, primary_key=True)
    posts = db.relationship(\"Post\", lazy=True)

    @classmethod
    def exported(cls):
        return [user.posts for user in cls.query.all()]  # heuristic EFF126


class Post(db.Model):
    id = db.Column(db.Integer, primary_key=True)
    user_id = db.Column(db.ForeignKey(\"user.id\"))
";
    let used = "\
from sqlalchemy.orm import joinedload

from app.models import User


def posts():
    for user in User.query.filter_by(id=5):  # heuristic EFF126
        print(user.posts)


def loaded():
    for user in User.query.options(joinedload(User.posts)):
        print(user.posts)
";
    check_tiers(
        "eff126_flask_sqlalchemy",
        "EFF126",
        &[("app/models.py", models), ("app/use.py", used)],
    );
}

/// SQLModel hands the options of SQLAlchemy on in a dictionary, of which the last entry of a name
/// counts.
#[test]
fn sqlmodel() {
    let models = "\
from sqlmodel import Field, Relationship, SQLModel

from app.settings import LOADING


class Team(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    heroes: list[\"Hero\"] = Relationship(sa_relationship_kwargs={\"cascade\": \"all, delete-orphan\"})
    guests: list[\"Hero\"] = Relationship(sa_relationship_kwargs={\"lazy\": \"selectin\"})
    rivals: list[\"Hero\"] = Relationship(sa_relationship_kwargs={**LOADING, \"lazy\": \"select\"})
    scouts: list[\"Hero\"] = Relationship(sa_relationship_kwargs={\"lazy\": \"select\", **LOADING})
    trainers: list[\"Hero\"] = Relationship(sa_relationship_kwargs=LOADING)


class Hero(SQLModel, table=True):
    team_id: int | None = Field(default=None, foreign_key=\"team.id\")
";
    let used = "\
from sqlmodel import Session, select

from app.models import Team


def heroes(session: Session):
    for team in session.exec(select(Team)):  # heuristic EFF126
        print(team.heroes)


def guests(session: Session):
    for team in session.exec(select(Team)):
        print(team.guests)


def rivals(session: Session):
    for team in session.exec(select(Team)):  # heuristic EFF126
        print(team.rivals)


def scouts(session: Session):
    for team in session.exec(select(Team)):
        print(team.scouts, team.trainers)
";
    let files = [
        ("app/settings.py", "LOADING = {\"lazy\": \"selectin\"}\n"),
        ("app/models.py", models),
        ("app/use.py", used),
    ];
    check_tiers("eff126_sqlmodel", "EFF126", &files);
}

/// A module may declare a model in each branch of an `if`: a read of its relation runs a query when
/// it does after either.
#[test]
fn a_model_declared_in_both_branches() {
    let baskets = "\
from __future__ import annotations

import os

from sqlalchemy.orm import Mapped, mapped_column, relationship

from app.models import Base, Item, Note


if os.environ.get(\"EAGER\"):

    class Basket(Base):
        __tablename__ = \"basket\"
        id: Mapped[int] = mapped_column(primary_key=True)
        items: Mapped[list[Item]] = relationship(lazy=\"selectin\")
        notes: Mapped[list[Note]] = relationship(order_by=\"Note.id\")

else:

    class Basket(Base):
        __tablename__ = \"basket\"
        id: Mapped[int] = mapped_column(primary_key=True)
        items: Mapped[list[Item]] = relationship()
        notes: Mapped[list[Note]] = relationship()
";
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.baskets import Basket


def items(session: Session):
    for basket in session.scalars(select(Basket)):
        print(basket.items)


def notes(session: Session):
    for basket in session.scalars(select(Basket)):  # heuristic EFF126
        print(basket.notes)
";
    check(
        "eff126_model_in_both_branches",
        &[("app/baskets.py", baskets), ("app/use.py", used)],
    );
}

/// Before Python 3.12 a comprehension is a function of its own, as a generator expression always is.
#[test]
fn comprehensions_that_are_functions() {
    let project = "\
[project]
name = \"app\"
version = \"1\"
requires-python = \">=3.11\"
";
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session, selectinload

from app.models import Order


def item_ids(order):
    return [item.id for item in order.items]


def read_by_another(session: Session):
    return {order.id: item_ids(order) for order in session.scalars(select(Order))}  # heuristic EFF126


def one_in_the_other(session: Session):
    return [[item.id for item in order.items] for order in session.scalars(select(Order))]  # heuristic EFF126


def loaded(session: Session):
    orders = session.scalars(select(Order).options(selectinload(Order.items)))
    return [item_ids(order) for order in orders]
";
    let shop = "\
from django.db import models


class Tag(models.Model):
    pass


class Basket(models.Model):
    tags = models.ManyToManyField(Tag)


def tags():
    for basket in Basket.objects.all():  # heuristic EFF126
        print([tag.id for tag in basket.tags.all()])
";
    check(
        "eff126_comprehensions",
        &[
            ("pyproject.toml", project),
            ("app/use.py", used),
            ("app/shop.py", shop),
        ],
    );
}

/// The report names the relations, and the function that reads each when it is another one.
#[test]
fn message() {
    let p = Project::new("eff126_message");
    p.write("app/__init__.py", "");
    p.write("app/models.py", MODELS);
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.models import Order


def view(order: Order):
    return sum(tag.id for item in order.items for tag in item.tags)


def export(session: Session):
    return dict((view(order), order.customer.name) for order in session.scalars(select(Order)))


def marks_of(order: Order):
    return order.marks


def printed(orders):
    for order in orders:
        print(order.marks)


def listed(session: Session):
    orders = session.scalars(select(Order)).all()
    printed(orders)
    return [marks_of(order) for order in orders]
";
    p.write("app/use.py", used);
    let (code, stdout, stderr) = p.heki(&["check", "--select", "EFF126", "--heuristic", "."]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains(
            "This loop reads `Item.tags` (in `app.use.view`), `Order.customer`, `Order.items` (in \
             `app.use.view`), which the query \
             of its rows does not load: each read runs a query of its own, except for a single \
             object whose key is null or that is loaded already"
        ),
        "{stdout}"
    );
    // The first of the two that read the relation.
    assert!(
        stdout.contains("This call reads `Order.marks` (in `app.use.printed`), which"),
        "{stdout}"
    );
}

/// A module and a package of its name: each file is judged by its own functions, whichever of them
/// an import finds.
#[test]
fn a_module_beside_the_package_of_its_name() {
    let p = Project::new("eff126_two_files_of_a_module");
    p.write("models.py", MODELS);
    p.write("dup.py", "def run(x):\n    return x\n");
    let used = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from models import Order


def run(session: Session):
    for order in session.scalars(select(Order)):
        print(order.items)
";
    p.write("dup/__init__.py", used);
    let (code, stdout, stderr) = p.heki(&["check", "--select", "EFF126", "--heuristic", "."]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("`Order.items`"), "{stdout}");
    let (code, stdout, stderr) = p.heki(&["recommend", "."]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// A migration runs once per database: its loops are left out, by the folder of the file and by
/// the name of the step, as `EFF103` leaves them out.
#[test]
fn a_loop_of_a_migration() {
    let step = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.models import Order


def fill(session: Session):
    for order in session.scalars(select(Order)):
        print(order.items)
";
    let steps = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.models import Order


def upgrade(session: Session):
    for order in session.scalars(select(Order)):
        print(order.items)


def downgrade(session: Session):
    for order in session.scalars(select(Order)):
        print(order.items)


def upgraded(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        print(order.items)
";
    let kept = step.replace("select(Order)):", "select(Order)):  # heuristic EFF126");
    check(
        "eff126_migrations",
        &[
            ("app/migrations/fill.py", step),
            ("app/alembic/versions/fill.py", step),
            ("app/migrations_of_users.py", &kept),
            ("app/steps.py", steps),
        ],
    );
}

/// What a migration does with rows it is handed is no loop of its caller, and a generator
/// expression in one is code of it.
#[test]
fn a_loop_of_a_migration_run_by_other_code() {
    let fill = "\
def fill(orders):
    for order in orders:
        print(order.items)


def shown(order):
    print(order.items)
";
    let steps = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.models import Order


def upgrade(orders, session: Session, ids):
    for order in orders:
        print(order.items)
    return sum(len(o.items) for _ in ids for o in session.scalars(select(Order)))


def upgraded(orders):
    for order in orders:
        print(order.items)
";
    let run = "\
from sqlalchemy import select
from sqlalchemy.orm import Session

from app.migrations.fill import fill, shown
from app.models import Customer, Order
from app.steps import upgrade, upgraded


def run(session: Session):
    orders = session.scalars(select(Order)).all()
    fill(orders)
    upgrade(orders, session, [1])


def run_in_batches(session: Session):
    for batch in session.scalars(select(Order)).partitions(500):
        fill(batch)


def run_per_customer(session: Session):
    for customer in session.scalars(select(Customer)):  # heuristic EFF126
        fill(customer.orders)


def run_and_loop(session: Session):
    for order in session.scalars(select(Order)):  # heuristic EFF126
        shown(order)


def run_other(session: Session):
    upgraded(session.scalars(select(Order)).all())  # heuristic EFF126
";
    check(
        "eff126_migrations_run",
        &[
            ("app/migrations/__init__.py", ""),
            ("app/migrations/fill.py", fill),
            ("app/steps.py", steps),
            ("app/run.py", run),
        ],
    );
}

/// The statements a migration sends per row are left out in the same places.
#[test]
fn a_statement_per_row_of_a_migration() {
    let of = |name: &str, mark: &str| {
        format!(
            "\
import sqlite3


def {name}(conn: sqlite3.Connection, rows):
    for row in rows:
        conn.execute(\"SELECT ?\", (row,)){mark}


def shown():
    def {name}(conn: sqlite3.Connection, rows):
        return max(conn.execute(\"SELECT ?\", (row,)).rowcount for row in rows){mark}

    return {name}
"
        )
    };
    let step = of("fill", "");
    let reported = "  # exact EFF103";
    check_tiers(
        "eff103_migrations",
        "EFF103",
        &[
            ("app/migrations/fill.py", &step),
            ("app/alembic/versions/fill.py", &step),
            ("app/migrations_of_users.py", &of("fill", reported)),
            ("app/up.py", &of("upgrade", "")),
            ("app/down.py", &of("downgrade", "")),
            ("app/steps.py", &of("upgraded", reported)),
        ],
    );
}
