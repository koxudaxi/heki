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

/// The annotation of a relation types it, whatever the call names.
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
    book.author.load()  # heuristic EFF101


async def one_or_none(book: Book):
    book.editor.load()  # heuristic EFF101


async def one_or_none_in_a_string(book: Book):
    book.reader.load()  # heuristic EFF101


async def of_a_subclass(novel: Novel):
    novel.author.load()  # heuristic EFF101


async def many(author: Author):
    for book in author.books:
        book.load()  # heuristic EFF101


async def through_two(author: Author):
    author.books[0].author.load()  # heuristic EFF101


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
    customer.profile.load()  # heuristic EFF101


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
    hero.team.load()  # heuristic EFF101


async def many(team: Team):
    for hero in team.heroes:
        hero.load()  # heuristic EFF101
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
    order.product.load()  # heuristic EFF101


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

/// A string names a class the library knows: a class of the same name that is no model is another
/// one, imported or beside the relation. A model may derive from a library's class.
#[test]
fn a_string_names_a_model_and_not_an_import() {
    let dto = "\
import time


class Product:
    def load(self):
        time.sleep(1)
";
    let product = "\
import time
from django.db import models


class Product(models.Model):
    def load(self):
        pass

    def fetch(self):
        time.sleep(1)
";
    let line = "\
import time
from django.db import models


class Product:
    def load(self):
        time.sleep(1)


class Line(models.Model):
    product = models.ForeignKey(\"Product\", on_delete=models.CASCADE)
";
    let member = "\
import time
from django.contrib.auth.models import AbstractUser


class Member(AbstractUser):
    def load(self):
        time.sleep(1)
";
    let order = "\
import time
from app.dto import Product
from django.db import models


class Order(models.Model):
    product = models.ForeignKey(\"Product\", on_delete=models.CASCADE)
    member = models.ForeignKey(\"users.Member\", on_delete=models.CASCADE)

    def load(self):
        time.sleep(1)


def show(product: Product):
    return product
";
    let used = "\
from shop.models.line import Line
from shop.models.order import Order
from users.models import Member


async def of_the_import(order: Order):
    order.product.load()


async def of_the_model(order: Order):
    order.product.fetch()  # heuristic EFF101


async def of_a_class_beside_it(line: Line):
    line.product.load()


async def of_the_model_beside_it(line: Line):
    line.product.fetch()  # heuristic EFF101


async def of_a_library_class(order: Order):
    order.member.load()  # heuristic EFF101


async def back_to_it(member: Member):
    for order in member.order_set.all():
        order.load()  # heuristic EFF101
";
    let files = [
        ("app/dto.py", dto),
        ("shop/__init__.py", ""),
        ("shop/models/__init__.py", ""),
        ("shop/models/product.py", product),
        ("shop/models/order.py", order),
        ("shop/models/line.py", line),
        ("users/__init__.py", ""),
        ("users/models.py", member),
        ("use.py", used),
    ];
    check_tiers("relations_string", "EFF101", &files);
}

/// A subclass may declare the relation again with another class, whose own reads give that one.
#[test]
fn a_relation_declared_again_in_a_subclass() {
    let models = "\
import time
from django.db import models
from sqlalchemy import ForeignKey
from sqlalchemy.orm import Mapped, mapped_column, relationship
from app.base import Base


class Customer(models.Model):
    def load(self):
        time.sleep(1)


class Partner(models.Model):
    def load(self):
        pass


class Order(models.Model):
    customer = models.ForeignKey(Customer, on_delete=models.CASCADE)

    class Meta:
        abstract = True


class PartnerOrder(Order):
    customer = models.ForeignKey(Partner, on_delete=models.CASCADE)


class Author(Base):
    __tablename__ = \"author\"


class Quiet(Base):
    def load(self):
        pass


class Book(Base):
    __tablename__ = \"book\"
    author: Mapped[Author] = relationship()
    editor: Mapped[Author] = relationship()


class Leaflet(Book):
    author: Mapped[Quiet] = relationship()
";
    let used = "\
from app.models import Book, Order, PartnerOrder


async def on_the_base(order: Order):
    order.customer.load()  # heuristic EFF101


async def on_the_subclass(order: PartnerOrder):
    order.customer.load()


async def annotated(book: Book):
    book.author.load()  # heuristic EFF101


async def annotated_once(book: Book):
    book.editor.load()  # heuristic EFF101
";
    let files = [
        ("app/base.py", BASE),
        ("app/models.py", models),
        ("app/use.py", used),
    ];
    check_tiers("relations_declared_again", "EFF101", &files);
}

/// An object of the project may have `Model` and `relationship` too, and what its call returns is
/// its own.
#[test]
fn an_object_of_the_project_is_no_library() {
    let db = "\
class Model:
    pass


class Proxy:
    def load(self):
        pass


def relationship(target, uselist=True):
    return Proxy()
";
    let models = "\
import time
from app import db


class Target(db.Model):
    def load(self):
        time.sleep(1)


class Owner(db.Model):
    target = db.relationship(Target, uselist=False)
";
    let used = "\
from app.models import Owner


async def one(owner: Owner):
    owner.target.load()  # heuristic EFF101
";
    let files = [
        ("app/db.py", db),
        ("app/models.py", models),
        ("app/use.py", used),
    ];
    check_tiers("relations_own_db", "EFF101", &files);
}

/// Only a Django model has relations: another class keeps the field object its body makes, and the
/// class it names gets no attribute. A class of a library (`AbstractUser`) may be a model.
#[test]
fn a_field_of_a_class_that_is_no_model() {
    let models = "\
import time
from django.contrib.auth.models import AbstractUser
from django.db import models


class Reporter(models.Model):
    def get_internal_type(self):
        time.sleep(1)


class Config:
    field = models.ForeignKey(Reporter, related_name=\"configs\", on_delete=models.CASCADE)
    one = models.OneToOneField(Reporter, related_name=\"config\", on_delete=models.CASCADE)

    def get_internal_type(self):
        time.sleep(1)


class Plain:
    pass


class Settings(Plain, dict):
    field = models.ForeignKey(Reporter, related_name=\"settings\", on_delete=models.CASCADE)
    one = models.OneToOneField(Reporter, related_name=\"setting\", on_delete=models.CASCADE)

    def get_internal_type(self):
        time.sleep(1)


class User(AbstractUser):
    editor = models.ForeignKey(Reporter, related_name=\"users\", on_delete=models.CASCADE)

    def get_internal_type(self):
        time.sleep(1)


class Article(models.Model):
    field = models.ForeignKey(Reporter, related_name=\"articles\", on_delete=models.CASCADE)
";
    let used = "\
from app.models import Article, Config, Reporter, Settings, User


async def of_known_bases(settings: Settings):
    settings.field.get_internal_type()


async def of_a_library_class(user: User):
    user.editor.get_internal_type()  # heuristic EFF101


async def back_to_a_library_class(reporter: Reporter):
    for user in reporter.users.all():
        user.get_internal_type()  # heuristic EFF101


async def no_model(config: Config):
    config.field.get_internal_type()
    config.one.get_internal_type()


async def back(reporter: Reporter):
    reporter.config.get_internal_type()
    reporter.setting.get_internal_type()


async def of_a_model(article: Article):
    article.field.get_internal_type()  # heuristic EFF101
";
    let files = [("app/models.py", models), ("app/use.py", used)];
    check_tiers("relations_no_model", "EFF101", &files);
}

/// What the call or the annotation of a SQLAlchemy relation says wins over the foreign keys:
/// `uselist=True` gives many, and an annotation that names no list gives no list. The class an
/// annotation names gets the `backref`, and a foreign key may name the column of a class.
#[test]
fn relations_said_beside_the_foreign_keys() {
    let models = "\
from sqlalchemy import ForeignKey, Table
from sqlalchemy.orm import Mapped, WriteOnlyMapped, mapped_column, relationship
from app.base import Base


friends = Table(\"friends\", Base.metadata)


class Kind:
    pass


class Parent(Base):
    __tablename__ = \"parent\"
    id: Mapped[int] = mapped_column(primary_key=True)
    written: WriteOnlyMapped[\"Child\"] = relationship(\"Child\")
    unread: \"Missing[Child]\" = relationship(\"Child\")
    pets: Mapped[list[\"Pet\"]] = relationship(backref=\"owner\")
    by_kind: Mapped[dict[Kind, \"Child\"]] = relationship(backref=\"holder\")
    friends = relationship(\"Pet\", friends, backref=\"hosts\")


class Child(Base):
    __tablename__ = \"child\"
    parent_id = mapped_column(ForeignKey(\"parent.id\"))
    parent: Mapped[Parent] = relationship(backref=\"children\")
    parents = relationship(Parent, uselist=True)


class Pet(Base):
    __tablename__ = \"pet\"
    owner_id = mapped_column(ForeignKey(Parent.id))
    keeper = relationship(Parent, backref=\"kept\")
";
    let used = "\
from app.models import Child, Kind, Parent, Pet


async def back_of_a_mapping(kind: Kind):
    for parent in kind.holder:
        parent.load()
    kind.holder.load()


async def many_to_many_by_position(parent: Parent, pet: Pet):
    for friend in parent.friends:
        friend.load()  # heuristic EFF101
    for host in pet.hosts:
        host.load()  # heuristic EFF101


async def many_said(child: Child):
    for parent in child.parents:
        parent.load()  # heuristic EFF101


async def not_one(child: Child):
    child.parents.load()


async def back_of_an_annotation(parent: Parent):
    for child in parent.children:
        child.load()  # heuristic EFF101


async def back_of_an_annotated_list(pet: Pet):
    pet.owner.load()  # heuristic EFF101


async def key_of_a_class(pet: Pet):
    pet.keeper.load()  # heuristic EFF101


async def back_by_the_key_of_a_class(parent: Parent):
    for pet in parent.kept:
        pet.load()  # heuristic EFF101


async def write_only(parent: Parent):
    for child in parent.written:
        child.load()


async def annotation_not_known(parent: Parent):
    for child in parent.unread:
        child.load()
";
    let files = [
        ("app/base.py", BASE),
        ("app/models.py", models),
        ("app/use.py", used),
    ];
    check_tiers("relations_said", "EFF101", &files);
}

/// Django makes the manager of a relation from the default manager of the related model, which may
/// have any name. Of several in one class heki does not know the first.
#[test]
fn related_managers_of_the_default_manager() {
    let models = "\
import time
from django.db import models


class Post(models.Model):
    pass


class BusyManager(models.Manager):
    def busy(self):
        time.sleep(1)


class Timed(models.Model):
    recent = BusyManager()

    class Meta:
        abstract = True


class Comment(models.Model):
    post = models.ForeignKey(Post, models.CASCADE, \"comments\")
    live = BusyManager()


class Note(Timed):
    post = models.ForeignKey(Post, related_name=\"notes\", on_delete=models.CASCADE)


class Draft(models.Model):
    post = models.ForeignKey(Post, related_name=\"drafts\", on_delete=models.CASCADE)
    plain = models.Manager()
    objects = BusyManager()


class Link(models.Model):
    post = models.ForeignKey(Post, related_name=\"links\", on_delete=models.CASCADE)
    tagged = models.ManyToManyField(Post, \"tags\")

    def load(self):
        time.sleep(1)
";
    let used = "\
from app.models import Post


async def of_another_name(post: Post):
    post.comments.busy()  # heuristic EFF101
    post.comments.count()  # heuristic EFF101


async def items_of_the_model(post: Post):
    for link in post.tags.all():
        link.load()  # heuristic EFF101


async def inherited(post: Post):
    post.notes.busy()  # heuristic EFF101


async def one_of_two(post: Post):
    post.drafts.busy()


async def of_the_library(post: Post):
    post.links.count()  # heuristic EFF101
";
    let files = [("app/models.py", models), ("app/use.py", used)];
    check_tiers("relations_default_manager", "EFF101", &files);
}

/// The base of the models may be an object a library makes, which heki knows no class of.
#[test]
fn relations_below_a_made_base() {
    let models = "\
import time
from sqlalchemy import Column, ForeignKey
from sqlalchemy.orm import declarative_base, relationship

Base = declarative_base()


class Author(Base):
    __tablename__ = \"author\"
    books = relationship(\"Book\")

    def load(self):
        time.sleep(1)


class Book(Base):
    __tablename__ = \"book\"
    author_id = Column(ForeignKey(\"author.id\"))
    author = relationship(\"Author\")

    def load(self):
        time.sleep(1)
";
    let used = "\
from app.models import Author, Book


async def one(book: Book):
    book.author.load()  # heuristic EFF101


async def many(author: Author):
    for book in author.books:
        book.load()  # heuristic EFF101
";
    let files = [("app/models.py", models), ("app/use.py", used)];
    check_tiers("relations_made_base", "EFF101", &files);
}
