//! What reading a relation between classes on an instance gives (`[[relations]]`): an attribute a
//! class body binds to `relationship(...)` or `ForeignKey(...)`, and the one it adds to the class
//! it names. Each coroutine calls a method that sleeps on what it read, so `EFF101` tells whether
//! heki knows the class, and its tier whether it is the only one.

mod common;

use common::check_tiers;

const BASE: &str = "\
import time

from sqlalchemy.orm import DeclarativeBase


class Base(DeclarativeBase):
    def load(self):
        time.sleep(1)
";

/// The annotation of a relation types it, whatever the call names, as the annotation of any
/// other attribute does.
#[test]
fn annotated_relations() {
    let models = "\
from __future__ import annotations
from typing import Optional
from sqlalchemy import ForeignKey
from sqlalchemy.orm import DynamicMapped, Mapped, mapped_column, relationship
from app.base import Base


class Author(Base):
    __tablename__ = \"author\"
    id: Mapped[int] = mapped_column(primary_key=True)
    books: Mapped[list[\"Book\"]] = relationship(back_populates=\"author\")
    drafts: DynamicMapped[Book] = relationship()


class Book(Base):
    __tablename__ = \"book\"
    id: Mapped[int] = mapped_column(primary_key=True)
    author_id: Mapped[int] = mapped_column(ForeignKey(\"author.id\"))
    author: Mapped[Author] = relationship(back_populates=\"books\")
    editor: Mapped[Optional[\"Author\"]] = relationship()
    reader: Mapped[\"Author | None\"] = relationship()


class Novel(Book):
    pass


class Report(Book):
    editor = None
";
    let used = "\
from app.models import Author, Book, Novel, Report


async def one(book: Book):
    book.author.load()  # exact EFF101


async def one_or_none(book: Book):
    book.editor.load()  # exact EFF101


async def one_or_none_in_a_string(book: Book):
    book.reader.load()  # exact EFF101


async def of_a_subclass(novel: Novel):
    novel.author.load()  # exact EFF101


async def many(author: Author):
    for book in author.books:
        book.load()  # exact EFF101


async def through_two(author: Author):
    author.books[0].author.load()  # exact EFF101


async def dynamic(author: Author):
    for book in author.drafts:
        book.load()


async def on_the_class():
    Book.author.load()


async def bound_again(report: Report):
    report.editor.load()
";
    let files = [
        ("app/base.py", BASE),
        ("app/models.py", models),
        ("app/use.py", used),
    ];
    check_tiers("relations_annotated", "EFF101", &files);
}

/// Without an annotation the foreign keys say which class reads one object of the other. A string
/// names the model, not another class of the same name, and a `backref` leads back.
#[test]
fn relations_by_name() {
    let customers = "\
from sqlalchemy import Column, ForeignKey, Integer, Table
from sqlalchemy.orm import relationship
from app.base import Base

tags = Table(\"customer_tag\", Base.metadata)


class Customer(Base):
    __tablename__ = \"customers\"
    id = Column(Integer, primary_key=True)
    profile = relationship(\"Profile\", uselist=False)
    tags = relationship(\"Tag\", secondary=tags, backref=\"tagged\")
    recent = relationship(\"Order\", lazy=\"dynamic\", viewonly=True)
    by_day = relationship(\"Order\", collection_class=dict, viewonly=True)
    parent_id = Column(ForeignKey(\"customers.id\"))
    parent = relationship(\"Customer\")


class Tag(Base):
    __tablename__ = \"tag\"


class Profile(Base):
    __tablename__ = \"profile\"
";
    let orders = "\
from sqlalchemy import Column, ForeignKey, Integer
from sqlalchemy.orm import backref, relationship
from app.base import Base
from app.customers import Customer


class Order(Base):
    __tablename__ = \"orders\"
    customer_id = Column(Integer, ForeignKey(\"customers.id\"))
    customer = relationship(\"Customer\", backref=\"orders\")
    items = relationship(\"Item\", back_populates=\"order\")
    receipt = relationship(\"Receipt\", uselist=False, backref=backref(\"order\", uselist=False))
    unknown = relationship(\"Missing\")


class Item(Base):
    __tablename__ = \"item\"
    order_id = Column(ForeignKey(\"orders.id\"))
    order = relationship(Order, back_populates=\"items\")


class Receipt(Base):
    __tablename__ = \"receipt\"
    order_id = Column(ForeignKey(\"orders.id\"))
";
    let schemas = "class Customer:\n    def load(self):\n        pass\n";
    let used = "\
from app.customers import Customer, Tag
from app.orders import Item, Order, Receipt


async def holds_the_key(order: Order):
    order.customer.load()  # heuristic EFF101


async def key_points_here(order: Order):
    for item in order.items:
        item.load()  # heuristic EFF101


async def class_passed(item: Item):
    item.order.load()  # heuristic EFF101


async def back(customer: Customer):
    for order in customer.orders:
        order.load()  # heuristic EFF101


async def back_with_keywords(receipt: Receipt):
    receipt.order.load()  # heuristic EFF101


async def one_said(customer: Customer):
    customer.profile.load()  # exact EFF101


async def many_to_many(customer: Customer):
    for tag in customer.tags:
        tag.load()  # heuristic EFF101


async def many_to_many_back(tag: Tag):
    for customer in tag.tagged:
        customer.load()  # heuristic EFF101


async def dynamic(customer: Customer):
    for order in customer.recent:
        order.load()


async def own_collection(customer: Customer):
    for order in customer.by_day:
        order.load()


async def self_referential(customer: Customer):
    customer.parent.load()


async def no_such_model(order: Order):
    order.unknown.load()


async def class_without_it(tag: Tag):
    tag.orders.load()
";
    let files = [
        ("app/base.py", BASE),
        ("app/customers.py", customers),
        ("app/orders.py", orders),
        ("app/schemas.py", schemas),
        ("app/use.py", used),
    ];
    check_tiers("relations_by_name", "EFF101", &files);
}

/// An object that gives `relationship` and the base class of the models gives relations to the
/// classes deriving from that base alone.
#[test]
fn relations_of_an_extension_object() {
    let models = "\
import time
from app.extensions import db


class Team(db.Model):
    def load(self):
        time.sleep(1)


class BaseModel(db.Model):
    __abstract__ = True


class Member(BaseModel):
    team_id = db.Column(db.Integer, db.ForeignKey(\"team.id\"))
    team = db.relationship(\"Team\", backref=\"members\")

    def load(self):
        time.sleep(1)


class Plain:
    team = db.relationship(\"Team\", uselist=False)
";
    let used = "\
from app.models import Member, Plain, Team


async def one(member: Member):
    member.team.load()  # heuristic EFF101


async def back(team: Team):
    for member in team.members:
        member.load()  # heuristic EFF101


async def no_model(plain: Plain):
    plain.team.load()
";
    let extensions = "from flask_sqlalchemy import SQLAlchemy\n\ndb = SQLAlchemy()\n";
    let files = [
        ("app/extensions.py", extensions),
        ("app/models.py", models),
        ("app/use.py", used),
    ];
    check_tiers("relations_extension", "EFF101", &files);
}

/// The annotation alone names the class of a SQLModel relation.
#[test]
fn sqlmodel_relations() {
    let models = "\
import time
from sqlmodel import Field, Relationship, SQLModel


class Team(SQLModel, table=True):
    id: int | None = Field(default=None, primary_key=True)
    heroes: list[\"Hero\"] = Relationship(back_populates=\"team\")

    def load(self):
        time.sleep(1)


class Hero(SQLModel, table=True):
    team_id: int | None = Field(default=None, foreign_key=\"team.id\")
    team: Team | None = Relationship(back_populates=\"heroes\")

    def load(self):
        time.sleep(1)
";
    let used = "\
from app.models import Hero, Team


async def one(hero: Hero):
    hero.team.load()  # exact EFF101


async def many(team: Team):
    for hero in team.heroes:
        hero.load()  # exact EFF101
";
    check_tiers(
        "relations_sqlmodel",
        "EFF101",
        &[("app/models.py", models), ("app/use.py", used)],
    );
}

/// A foreign key gives an instance of the model, and the related model a manager under the name
/// `related_name` gives it, or one made of the name of the declaring model.
#[test]
fn django_relations() {
    let shop = "\
import time
from django.conf import settings
from django.db import models


class Timed(models.Model):
    def load(self):
        time.sleep(1)


class Product(Timed):
    pass


class Order(Timed):
    product = models.ForeignKey(Product, on_delete=models.CASCADE)
    parent = models.ForeignKey(\"self\", null=True, related_name=\"+\", on_delete=models.CASCADE)
    tags = models.ManyToManyField(\"Tag\", related_name=\"orders\")
    owner = models.ForeignKey(settings.AUTH_USER_MODEL, on_delete=models.CASCADE)


class Tag(Timed):
    pass


class ShelfManager(models.Manager):
    def busy(self):
        time.sleep(1)


class Shelf(Timed):
    product = models.ForeignKey(Product, related_name=\"shelves\", on_delete=models.CASCADE)
    objects = ShelfManager()
";
    let billing = "\
from django.db import models
from shop.models import Timed


class Invoice(Timed):
    order = models.OneToOneField(\"shop.Order\", on_delete=models.CASCADE)


class Order(Timed):
    pass


class Refund(Timed):
    invoice = models.ForeignKey(to=\"billing.Invoice\", related_name=\"refunds\", on_delete=models.CASCADE)
    order = models.ForeignKey(\"Order\", related_name=\"%(class)s_set\", on_delete=models.CASCADE)
";
    let audit = "\
from django.db import models
from shop.models import Timed


class Entry(Timed):
    order = models.ForeignKey(\"Order\", on_delete=models.CASCADE)
";
    let used = "\
from audit.models import Entry
from billing.models import Invoice, Refund
from shop.models import Order, Product, Tag


async def one(order: Order):
    order.product.load()  # exact EFF101


async def itself(order: Order):
    order.parent.load()  # heuristic EFF101


async def many_to_many(order: Order):
    for tag in order.tags.all():
        tag.load()  # heuristic EFF101


async def many_to_many_back(tag: Tag):
    for order in tag.orders.all():
        order.load()  # heuristic EFF101


async def setting(order: Order):
    order.owner.load()


async def back_by_default(product: Product):
    for order in product.order_set.all():
        order.load()  # heuristic EFF101


async def back_with_the_models_own_manager(product: Product):
    product.shelves.busy()  # heuristic EFF101


async def of_another_app(invoice: Invoice):
    invoice.order.load()  # heuristic EFF101


async def one_to_one_back(order: Order):
    order.invoice.load()  # heuristic EFF101


async def by_keyword(refund: Refund):
    refund.invoice.load()  # heuristic EFF101


async def back_by_name(invoice: Invoice):
    for refund in invoice.refunds.all():
        refund.load()  # heuristic EFF101


async def back_not_by_default(invoice: Invoice):
    for refund in invoice.refund_set.all():
        refund.load()


async def two_models_of_the_name(entry: Entry):
    entry.order.load()
";
    let files = [
        ("shop/__init__.py", ""),
        ("shop/models.py", shop),
        ("billing/__init__.py", ""),
        ("billing/models.py", billing),
        ("audit/__init__.py", ""),
        ("audit/models.py", audit),
        ("use.py", used),
    ];
    check_tiers("relations_django", "EFF101", &files);
}
