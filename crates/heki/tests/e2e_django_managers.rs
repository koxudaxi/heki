//! Django model managers and model bases through the ecosystem catalog: `Model.objects` and the
//! managers a model's body declares are `Manager`s whose query methods run what the catalog's
//! `QuerySet` methods run (`[[class_attributes]]`), and `Model` keeps what its subclasses' code
//! stores in the instance (`plain_attributes_except`).

mod common;

use common::Project;
use serde_json::Value;

/// `(line, rule with its tier, qualname, target)` of every diagnostic of `heki check` with
/// `rules` selected on the one-file project `rel` holding `source`.
fn check(name: &str, rel: &str, source: &str, rules: &str) -> Vec<(u64, String, String, String)> {
    let p = Project::new(name);
    p.write(rel, source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", rules]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                match d["certainty"].as_str() {
                    Some("heuristic") => {
                        format!("{} [heuristic]", d["rule_code"].as_str().unwrap())
                    }
                    _ => d["rule_code"].as_str().unwrap().to_owned(),
                },
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(line: u64, code: &str, qualname: &str, target: &str) -> (u64, String, String, String) {
    (line, code.into(), qualname.into(), target.into())
}

const MANAGERS: &str = r#"from django.db import models


class StreamManager(models.Manager):
    def live(self):
        return self.filter(live=True)


class Stream(models.Model):
    name = models.CharField(max_length=60)


class Custom(models.Model):
    objects = StreamManager()


class Extra(models.Model):
    published = StreamManager()


def tp_default_manager_get(ids: list[int]) -> None:
    for i in ids:
        Stream.objects.get(id=i)


def tp_declared_manager_get(ids: list[int]) -> None:
    for i in ids:
        Custom.objects.get_or_create(id=i)


def tp_class_method_manager(cls: type[Stream], ids: list[int]) -> None:
    for i in ids:
        cls.objects.count()


def tn_lazy_filter(ids: list[int]) -> None:
    for i in ids:
        Stream.objects.filter(id=i)
        Custom.objects.live()


def tn_other_manager_declared(ids: list[int]) -> None:
    for i in ids:
        Extra.objects.get(id=i)


def tn_once(i: int) -> None:
    Stream.objects.get(id=i)
"#;

/// A query through a model's default manager, or through one its body declares, per item is an
/// exact N+1; a lazy method or a project method building a lazy `QuerySet` sends nothing, and a
/// model declaring another manager gets no `objects`.
#[test]
fn manager_queries_per_item() {
    assert_eq!(
        check("django_managers", "app/models.py", MANAGERS, "EFF103"),
        vec![
            d(
                23,
                "EFF103",
                "tp_default_manager_get",
                "django.db.models.Manager.get"
            ),
            d(
                28,
                "EFF103",
                "tp_declared_manager_get",
                "django.db.models.Manager.get_or_create"
            ),
            d(
                33,
                "EFF103",
                "tp_class_method_manager",
                "django.db.models.Manager.count"
            ),
        ]
    );
}

const UNKNOWN_MANAGERS: &str = r#"from django.db import models
from vendor.managers import VendorManager


class Books(models.QuerySet):
    pass


class Vendored(models.Model):
    objects = VendorManager()


class FromQuerySet(models.Model):
    objects = Books.as_manager()


class Built(models.Model):
    custom = Books.as_manager()


class Related(models.Model):
    tags = models.ManyToManyField(Vendored)


def make_manager():
    return Books.as_manager()


class Made(models.Model):
    custom = make_manager()


class Helper:
    pass


class Mixed(models.Model, Helper):
    pass


class Rebound(models.Model):
    pass


Rebound.objects = VendorManager()


class ModelMeta(models.base.ModelBase):
    pass


class Metaclassed(models.Model, metaclass=ModelMeta):
    pass


def tn_unknown_managers(ids: list[int], related: list[Related]) -> None:
    for i in ids:
        Metaclassed.objects.get(id=i)
        Vendored.objects.get(id=i)
        FromQuerySet.objects.get(id=i)
        Built.objects.get(id=i)
        Made.objects.get(id=i)
        Mixed.objects.get(id=i)
        Rebound.objects.get(id=i)
    for r in related:
        r.tags.count()
"#;

/// A manager of a class heki does not know, one `as_manager()` builds, a model whose body may
/// declare one (through a call of a project function too), a project class after the model base,
/// a manager stored on the class outside its body, a model a metaclass of its own creates, and
/// a related manager leave the calls unknown.
#[test]
fn unknown_managers_stay_unknown() {
    assert_eq!(
        check(
            "django_unknown_managers",
            "app/models.py",
            UNKNOWN_MANAGERS,
            "EFF103"
        ),
        vec![]
    );
}

const MODEL_WRITES: &str = r#"from functools import cached_property

from django.db import models


class Session(models.Model):
    def __init__(self, *args, **kwargs) -> None:
        super().__init__(*args, **kwargs)
        self.expires = None

    @cached_property
    def is_expired(self) -> bool:
        return self.expires is not None

    def expire(self, now) -> None:
        self.expires = now


class Field(models.Model):
    expires = models.DateTimeField(null=True)

    @cached_property
    def is_expired(self) -> bool:
        return self.expires is not None

    def expire(self, now) -> None:
        self.expires = now


class Keyed(models.Model):
    @cached_property
    def label(self) -> str:
        return str(self.pk)

    def reset(self) -> None:
        self.pk = None
"#;

/// `Model` defines no attribute hooks: a write of an attribute a model's code sets stores in
/// the instance, so the stale cached property is exact. A class-body field (Django replaces it
/// with a descriptor) and `pk` (a property of `Model`) keep the report heuristic.
#[test]
fn model_base_writes_are_plain() {
    assert_eq!(
        check(
            "django_model_writes",
            "app/models.py",
            MODEL_WRITES,
            "MUT101"
        ),
        vec![
            d(
                16,
                "MUT101",
                "Session.expire",
                "Session.expires->is_expired"
            ),
            d(
                27,
                "MUT101 [heuristic]",
                "Field.expire",
                "Field.expires->is_expired"
            ),
            d(36, "MUT101 [heuristic]", "Keyed.reset", "Keyed.pk->label"),
        ]
    );
}

const OVERRIDING_MANAGERS: &str = r#"from django.db import models


class Books(models.QuerySet):
    def count(self):
        return 0


class Live(models.Manager):
    def get_queryset(self):
        return super().get_queryset().filter(live=True)

    def total(self):
        return super().count()


class Named(models.Manager):
    def named(self, name):
        return self.filter(name=name)

    def total(self):
        return super().count()


class Chosen(models.Manager):
    _queryset_class = Books


BookManager = models.Manager.from_queryset(Books)


class Shelved(models.Manager.from_queryset(Books)):
    pass


class Article(models.Model):
    objects = Live()


class Note(models.Model):
    objects = Named()


class Box(models.Model):
    objects = Chosen()


class Book(models.Model):
    objects = BookManager()


class Shelf(models.Model):
    objects = Shelved()


class Stream(models.Model):
    pass


def tp_inherited_query(ids: list[int]) -> None:
    for i in ids:
        Note.objects.count()


def tp_inherited_through_super(ids: list[int]) -> None:
    for i in ids:
        Note.objects.total()


def tn_overriding_get_queryset(ids: list[int]) -> None:
    for i in ids:
        Article.objects.count()
        Article.objects.total()


def tn_own_queryset_class(ids: list[int]) -> None:
    for i in ids:
        Box.objects.count()


def tn_from_queryset(ids: list[int]) -> None:
    for i in ids:
        Book.objects.count()
        Shelf.objects.count()


def tn_default_manager_with_an_overriding_subclass(ids: list[int]) -> None:
    for i in ids:
        Stream.objects.count()
"#;

const COUNT: &str = "django.db.models.Manager.count";

/// A manager's query methods run what its `get_queryset()` gives: a manager that binds
/// `get_queryset` or `_queryset_class` (or a subclass of one, which a default `Manager` may be,
/// R2) runs its own code under them, so a query through it per item is a heuristic N+1, also
/// through `super()`. A manager that only adds methods keeps the inherited query exact, and
/// one `from_queryset()` builds is unknown.
#[test]
fn managers_binding_what_their_queries_use() {
    assert_eq!(
        check(
            "django_overriding_managers",
            "app/models.py",
            OVERRIDING_MANAGERS,
            "EFF103"
        ),
        vec![
            d(62, "EFF103", "tp_inherited_query", COUNT),
            d(67, "EFF103", "tp_inherited_through_super", COUNT),
            d(
                72,
                "EFF103 [heuristic]",
                "tn_overriding_get_queryset",
                COUNT
            ),
            d(
                73,
                "EFF103 [heuristic]",
                "tn_overriding_get_queryset",
                COUNT
            ),
            d(78, "EFF103 [heuristic]", "tn_own_queryset_class", COUNT),
            d(
                89,
                "EFF103 [heuristic]",
                "tn_default_manager_with_an_overriding_subclass",
                COUNT
            ),
        ]
    );
}

const REBOUND_MODELS: &str = r#"from django.db import models


class Named(models.Manager):
    def named(self, name):
        return self.filter(name=name)


class Stream(models.Model):
    pass


class Note(models.Model):
    objects = Named()
"#;

const REBOUND_USE: &str = r#"from app.models import Note, Stream


def tp_per_item(ids: list[int]) -> None:
    for i in ids:
        Stream.objects.count()
        Note.objects.count()
"#;

const REBINDING_MODULE: &str = r#"from app.models import Note, Stream


class Counted:
    def count(self) -> int:
        return 0


Stream.objects = Counted()
Note.objects = Counted()
"#;

/// A module that stores another object as `objects` on a model replaces the manager the model
/// has, the default one or the one its body declares: the queries through it are no longer
/// known, and come back exact without that module.
#[test]
fn a_manager_another_module_replaces_is_unknown() {
    let p = Project::new("django_rebound_managers");
    p.write("app/__init__.py", "");
    p.write("app/models.py", REBOUND_MODELS);
    p.write("app/use.py", REBOUND_USE);
    let exact = |p: &Project| {
        let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF103"]);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        diags
            .iter()
            .map(|d| (d["line"].as_u64().unwrap(), d["certainty"].clone()))
            .collect::<Vec<_>>()
    };
    let before = exact(&p);
    assert_eq!(before.len(), 2, "{before:?}");
    assert!(before.iter().all(|(_, c)| c != "heuristic"), "{before:?}");
    p.write("app/patch.py", REBINDING_MODULE);
    assert_eq!(exact(&p), vec![]);
}

const OWNED_MODELS: &str = r#"from django.db import models


class Order(models.Model):
    status = models.CharField(max_length=20)


class RushProxy(Order):
    class Meta:
        proxy = True


class Written(models.Model):
    objects = models.Manager()
    status = models.CharField(max_length=20)


class OrderQuerySet(models.QuerySet):
    pass


class Custom(models.Model):
    objects = OrderQuerySet.as_manager()
    status = models.CharField(max_length=20)
"#;

/// Every call here ran on Django 6.1.4 with an in-memory SQLite database: those named `finds_`
/// gave an instance of the model, the others what their comment names.
const FOUND: &str = r#"from django.db import models
from django.db.models import QuerySet

from app.models import Custom, Order, RushProxy, Written


def finds_get() -> None:
    Order.objects.get(id=1).status = "a"


def finds_created() -> None:
    order = Order.objects.create(status="new")
    order.status = "a"


def finds_filtered_first() -> None:
    order = Order.objects.filter(id=1).exclude(id=2).order_by("id").first()
    if order is not None:
        order.status = "a"


def finds_iterated() -> None:
    for order in Order.objects.all():
        order.status = "a"


def finds_iterated_manager_rows() -> None:
    for order in Order.objects.filter(status="new"):
        order.status = "a"


def finds_item() -> None:
    Order.objects.all()[0].status = "a"


def finds_through_the_class(model: type[Order]) -> None:
    model.objects.last().status = "a"


def finds_proxy() -> None:
    RushProxy.objects.get(id=1).status = "a"


async def finds_later() -> None:
    order = await Order.objects.aget(id=1)
    order.status = "a"
    (await Order.objects.filter(id=1).afirst()).status = "a"


async def finds_iterated_later() -> None:
    async for order in Order.objects.all():
        order.status = "a"


def finds_with_a_written_manager() -> None:
    Written.objects.get(id=1).status = "a"


def finds_item_of_an_annotated_one(orders: QuerySet[Order]) -> None:
    orders[0].status = "a"


def finds_iterated_annotated_one(orders: models.QuerySet[Order]) -> None:
    for order in orders:
        order.status = "a"


def finds_first_of_an_annotated_one(orders: QuerySet[Order]) -> None:
    orders.first().status = "a"


def finds_filtered_annotated_one(orders: QuerySet[Order]) -> None:
    orders.filter(id=1).get().status = "a"


# `tuple`
def of_get_or_create() -> None:
    Order.objects.get_or_create(id=1).status = "a"


# `dict`
def of_in_bulk() -> None:
    Order.objects.in_bulk([1]).status = "a"


# `tuple`
def of_values_list() -> None:
    Order.objects.values_list("id").first().status = "a"


# `dict`
def of_values() -> None:
    Order.objects.filter(id=1).values().first().status = "a"


# `QuerySet`
def of_a_slice() -> None:
    Order.objects.all()[0:1].status = "a"


# `Custom`: a manager of the project's own may give another object.
def of_a_custom_manager() -> None:
    Custom.objects.filter(id=1).first().status = "a"
"#;

/// The rule judging the write of `status` in each function of [`FOUND`], `MUT201` where heki knows
/// that the object is a model the contract names, `MUT205` where it knows no class of it.
#[test]
fn a_manager_gives_instances_of_its_model() {
    let p = Project::new("django_found");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "app"

[[tool.heki.write-owners]]
name = "status"
targets = ["app.models.Order.status", "app.models.Written.status", "app.models.Custom.status"]
unresolved = "report"
allowed-writers = ["app.models.*"]
"#,
    )
    .write("app/__init__.py", "")
    .write("app/models.py", OWNED_MODELS)
    .write("app/views.py", FOUND);
    let args = ["--output-format", "json", "--select", "MUT201,MUT205"];
    let (code, stdout, stderr) = p.check(&args);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let found: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    assert_eq!(found.len(), 22, "{stdout}");
    for d in &found {
        let name = d["qualname"].as_str().unwrap();
        let rule = match name.starts_with("finds_") {
            true => "MUT201",
            false => "MUT205",
        };
        assert_eq!(d["rule_code"], rule, "{name}");
        if name == "finds_proxy" {
            assert_eq!(d["target"], "app.models.Order.status");
        }
    }
}
