//! Which functions a call runs, end to end through the real binary: methods found along
//! Python's MRO (C3 linearization), constructing a named class (its own `__init__`, not a
//! subclass's) and calling a method through it, class methods called through their class,
//! calling an instance (`__call__`), constructions through a module, the targets of `with`
//! statements, module-level names bound twice, a package's name over a submodule of the same
//! name (`from pkg import parse`), the names a star import binds, the parameters `*` arguments
//! bind, the candidates of a call (implementations of a protocol, overrides, members of a
//! union) its arguments can bind, the keys of a mapping it unpacks with `**` among them, the
//! implementations of a protocol only test code sees, project methods named like container
//! mutators, augmented assignments, the bases of class statements in functions, what calling
//! and awaiting an `async def` give, the candidates an awaited call drops (a plain `def` whose
//! result cannot be awaited), and the types of globals and instance attributes, which every
//! store of each must agree on.
//!
//! Every fixture marks the lines that must be reported with the rule code in a comment
//! (`# EFF101`); every other line must not be.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
extend-select = ["MUT108"]

[[tool.heki.write-owners]]
name = "model"
targets = ["Model.items", "Holder.stats", "Holder.tally"]
"#;

/// `(path, line, rule)` of every diagnostic of `rules`.
fn reported(p: &Project, rules: &[&str]) -> Vec<(String, u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<(String, u64, String)> = diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
            )
        })
        .filter(|(_, _, r)| rules.contains(&r.as_str()))
        .collect();
    out.sort();
    out
}

/// The `(path, line, rule)` marks of `files`: a line ending in `# <RULE>` for each of `rules`.
fn marked(files: &[(&str, &str)], rules: &[&str]) -> Vec<(String, u64, String)> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (i, line) in text.lines().enumerate() {
            for rule in rules {
                if line.trim_end().ends_with(&format!("# {rule}")) {
                    out.push(((*path).to_owned(), i as u64 + 1, (*rule).to_owned()));
                }
            }
        }
    }
    out.sort();
    out
}

fn check_marks(name: &str, files: &[(&str, &str)], rules: &[&str]) {
    check_marks_in(name, CONFIG, files, rules);
}

/// [`check_marks`] under the configuration `config`, giving back the project checked.
fn check_marks_in(name: &str, config: &str, files: &[(&str, &str)], rules: &[&str]) -> Project {
    let rules = common::with_tiers(rules);
    let rules = rules.as_slice();
    let p = Project::new(name);
    p.write("pyproject.toml", config);
    p.write("pkg/__init__.py", "");
    for (path, text) in files {
        p.write(path, text);
    }
    assert_eq!(reported(&p, rules), marked(files, rules));
    p
}

/// `Leaf(Left, Right)` finds `Right.read` before `Root.read`, which `Left` inherits.
const DIAMOND: &str = r#"import time


class Root:
    def read(self):
        return 1


class Left(Root):
    pass


class Right(Root):
    def read(self):
        time.sleep(1)


class Leaf(Left, Right):
    pass


class Plain(Left):
    pass


async def leaf(x: Leaf):
    x.read()  # EFF101


async def plain(x: Plain):
    x.read()
"#;

#[test]
fn methods_are_found_along_the_c3_linearization() {
    check_marks("mro_c3", &[("pkg/diamond.py", DIAMOND)], &["EFF101"]);
}

const BACKEND: &str = r#"import time


class Backend:
    def flush(self):
        time.sleep(1)
"#;

/// Subclasses of `Backend`, in another module, binding `flush` in their bodies.
const BOUND_IN_BODIES: &str = r#"import time
from typing import TYPE_CHECKING, Self

from pkg.backend import Backend


def build():
    return None


def wait():
    time.sleep(1)


def close(self):
    time.sleep(1)


class Memory(Backend):
    def close(self):
        pass

    flush = close


class Draining(Backend):
    def drain(self):
        time.sleep(1)

    flush = drain


class Built(Backend):
    flush = build()


class Middle(Backend):
    flush = build()


class Leaf(Middle):
    pass


class Maybe(Backend):
    def close(self):
        pass

    if time.time() > 0:
        flush = close


class Early(Backend):
    flush = close

    def close(self):
        pass


class Plain(Backend):
    def close(self):
        pass


class Typed(Backend):
    if TYPE_CHECKING:
        flush = build()


class Quiet:
    def flush(self):
        pass


class Slow:
    def flush(self):
        time.sleep(1)


class Picked(Quiet, Slow):
    flush = Slow.flush


class Disk(Backend):
    pass


class Inherited(Quiet, Disk):
    flush = Disk.flush


def quiet(self):
    pass


class Named(Backend):
    flush = quiet


class Chained(Named):
    def flush(self):
        super().flush()


class Stored(Backend):
    pass


Stored.flush = quiet


class Copied:
    flush = Stored.flush


class Remote:
    def get(self, key):
        time.sleep(1)


class Cache(dict, Remote):
    pass


class Local(Cache):
    lookup = Cache.get


class Source:
    @classmethod
    def make(cls) -> Self:
        return cls()

    @classmethod
    def same(cls):
        return cls

    def run(self):
        pass


class Destination:
    make = Source.make
    same = Source.same

    def run(self):
        time.sleep(1)


class Waits:
    @classmethod
    def drain(cls):
        time.sleep(1)

    @staticmethod
    def sync():
        time.sleep(1)

    @classmethod
    def first_of(cls, first, second=build):
        first()

    @staticmethod
    def load(owner, primary, fallback=build):
        return primary() or fallback()


class Reader:
    drain = Waits.drain
    sync = Waits.sync
    first_of = Waits.first_of
    load = Waits.load


async def alias():
    Memory().flush()


async def alias_through_the_class(obj):
    Memory.flush(obj)


async def alias_of_a_waiting_method():
    Draining().flush()  # EFF101


async def alias_on_a_parameter(d: Draining):
    d.flush()  # EFF101


async def unknown():
    Built().flush()  # EFF101 [heuristic]


async def shadowed_in_a_middle_class():
    Leaf().flush()  # EFF101 [heuristic]


async def bound_on_some_paths():
    Maybe().flush()  # EFF101 [heuristic]


async def a_global_read_before_the_def():
    Early().flush()  # EFF101


async def the_base_method():
    Plain().flush()  # EFF101


async def bound_only_for_type_checkers():
    Typed().flush()  # EFF101


async def a_method_of_a_later_base():
    Picked().flush()  # EFF101


async def a_method_a_base_inherits():
    Inherited().flush()  # EFF101


async def super_past_a_function_a_class_binds():
    Chained().flush()  # EFF101 [heuristic]


async def a_method_the_module_stores_again():
    Copied().flush()


async def a_member_a_library_base_defines_first():
    Local().lookup("key")


async def a_class_method_another_class_binds():
    Destination().make().run()


async def the_class_a_class_method_another_class_binds_is_bound_to():
    Destination.same()().run()


async def a_class_method_read_from_another_class():
    Reader().drain()  # EFF101


async def a_static_method_read_from_another_class():
    Reader.sync()  # EFF101


async def a_class_method_another_class_binds_takes_the_arguments_past_cls():
    Reader.first_of(build, wait)


async def the_first_argument_of_a_class_method_another_class_binds():
    Reader.first_of(wait)  # EFF101


async def a_class_method_named_through_its_class():
    handler = Waits.first_of
    handler(build, wait)


async def a_static_method_another_class_binds_read_on_an_instance():
    Reader().load(lambda: 1, wait)
"#;

/// A name a class body binds (`flush = close`, `flush = build()`, `if cond: flush = close`)
/// hides the bases' methods of the name: an alias of a method of the body runs that method, an
/// attribute of a class of the module (`flush = Slow.flush`, `flush = Disk.flush`) what that
/// class's lookup finds (unless the module stores it on that class again or a library base such
/// as `dict` may define it first), a `classmethod` or a `staticmethod` found there being the
/// object the read gives, bound to that class or to none, and a function of the module
/// (`flush = close`, read before the body's `def close`) that function. Any other
/// binding holds an object heki does not name, also for a subclass of a class binding it and
/// for `super()` past a class binding a function: the base's method is one candidate, no exact
/// claim. A class binding nothing, or only under `if TYPE_CHECKING:`, runs the base's method.
#[test]
fn a_name_a_class_body_binds_hides_the_methods_of_its_bases() {
    check_marks(
        "class_body_binding",
        &[
            ("pkg/backend.py", BACKEND),
            ("pkg/stores.py", BOUND_IN_BODIES),
        ],
        &["EFF101"],
    );
}

/// Classes whose `classmethod`s, `staticmethod`s and methods come from their bases.
const INHERITED_WAITS: &str = r#"import sys
import time


def build():
    return None


class Base:
    @classmethod
    def drain(cls):
        time.sleep(1)

    @staticmethod
    def sync():
        time.sleep(1)

    @staticmethod
    def load(owner, primary, fallback=build):
        return primary() or fallback()

    def fetch(self):
        time.sleep(1)


class Waits(Base):
    pass


class Quieter(Base):
    @classmethod
    def drain(cls):
        pass


class Leaf(Quieter):
    pass


class Cached(dict, Base):
    pass


class Direct:
    @classmethod
    def drain(cls):
        time.sleep(1)


class Quiet:
    @classmethod
    def drain(cls):
        pass


if sys.platform == "win32":
    class Branched(Quiet):
        pass
else:
    class Branched(Base):
        pass


class Patched:
    @classmethod
    def close(cls):
        time.sleep(1)


class PatchedLeaf(Patched):
    pass


def register(cls):
    cls.flush = staticmethod(build)
    return cls


class Flushes:
    @staticmethod
    def flush():
        time.sleep(1)


@register
class Registered(Flushes):
    pass


class Resets:
    @classmethod
    def reset(cls):
        time.sleep(1)


class Meta(type):
    @property
    def reset(cls):
        return build


class Metered(Resets, metaclass=Meta):
    pass


class Swapped(Base):
    pass


class QuietSwapped(Swapped):
    @classmethod
    def drain(cls):
        pass


if sys.platform != "win32":
    Swapped = QuietSwapped
"#;

/// Class bodies, in another module, binding names to attributes the classes they read inherit.
const INHERITED_READERS: &str = r#"import time

from pkg.waits import (
    Branched,
    Cached,
    Direct,
    Leaf,
    Metered,
    Patched,
    PatchedLeaf,
    Registered,
    Swapped,
    Waits,
)


def wait():
    time.sleep(1)


def quiet(cls):
    return None


Patched.close = classmethod(quiet)


class Reader:
    drain = Waits.drain
    sync = Waits.sync
    load = Waits.load
    fetch = Waits.fetch


class LeafReader:
    drain = Leaf.drain


class CachedReader:
    drain = Cached.drain


class DirectReader:
    drain = Direct.drain


class BranchedReader:
    drain = Branched.drain


class PatchedReader:
    close = PatchedLeaf.close


class RegisteredReader:
    flush = Registered.flush


class MeteredReader:
    reset = Metered.reset


class SwappedReader:
    drain = Swapped.drain


async def a_class_method_an_imported_class_inherits():
    Reader().drain()  # EFF101


async def a_static_method_an_imported_class_inherits():
    Reader.sync()  # EFF101


async def a_method_an_imported_class_inherits_binds_the_instance():
    Reader().fetch()


async def an_inherited_static_method_read_on_an_instance():
    Reader().load(lambda: 1, wait)


async def the_first_class_along_the_mro_defining_it():
    LeafReader.drain()


async def a_library_base_may_define_it_first():
    CachedReader().drain()


async def a_class_method_the_imported_class_defines():
    DirectReader().drain()  # EFF101


async def a_class_method_another_class_statement_may_not_inherit():
    BranchedReader().drain()


async def a_class_method_another_module_replaces_on_the_base():
    PatchedReader.close()


async def a_static_method_a_decorator_replaces():
    RegisteredReader.flush()


async def a_class_method_a_metaclass_property_hides():
    MeteredReader.reset()


async def a_class_method_of_a_class_its_module_binds_again():
    SwappedReader.drain()
"#;

/// A class body binding a name to a `classmethod` or a `staticmethod` of a class of another
/// module that the class inherits (`drain = Waits.drain`, `Waits` deriving from `Base`) holds
/// what reading it on that class finds along its MRO, as for a class defining it: a method bound
/// to that class, or a plain function (which an instance reads as a method binding it). A
/// library base before the defining class may define the name first, another `class` statement
/// of the class may give it another MRO, another module or a decorator may store the name on a
/// class along it, a metaclass may hide it, and its module may bind the class's name to another
/// class: no exact claim. A method found there binds an
/// instance of the class holding the copy, which its code does not take for its own.
#[test]
fn a_class_body_binding_an_inherited_attribute_holds_what_the_lookup_finds() {
    check_marks(
        "class_body_binding_inherited",
        &[
            ("pkg/waits.py", INHERITED_WAITS),
            ("pkg/readers.py", INHERITED_READERS),
        ],
        &["EFF101"],
    );
}

/// Classes holding in their bodies a function and a `staticmethod` that return an argument, and one
/// holding a `classmethod` of a class whose metaclass gives another object for it.
const HOLDS_A_CHOICE: &str = r#"import time


class Quiet:
    def run(self):
        pass


class Loud:
    def run(self):
        time.sleep(1)


def pick(owner, primary, fallback=None):
    return primary


class Source:
    @staticmethod
    def choose(owner, primary, fallback=None):
        return primary


class Reader:
    pick = pick
    choose = Source.choose
    kept = staticmethod(pick)


async def an_instance_is_the_first_argument_of_a_function():
    Reader().pick(Quiet(), Loud()).run()


async def an_instance_is_the_first_argument_of_a_static_method_read_from_its_class():
    Reader().choose(Quiet(), Loud()).run()


async def a_static_method_of_the_class_takes_the_arguments_as_written():
    Reader().kept(Quiet(), Loud()).run()  # EFF101


async def the_class_passes_the_arguments_as_written():
    Reader.choose(Quiet(), Loud()).run()  # EFF101


def quiet():
    pass


class Meta(type):
    def __getattribute__(cls, name):
        if name == "flush":
            return quiet
        return super().__getattribute__(name)


class Hooked(metaclass=Meta):
    @classmethod
    def flush(cls):
        time.sleep(1)


class Copies:
    flush = Hooked.flush


async def a_metaclass_gives_another_object_for_the_name():
    Copies.flush()
"#;

/// An instance reading a function its class body holds (`pick = pick`), also one a `staticmethod`
/// of another class gives (`choose = Source.choose`), passes itself as the first argument: the
/// call returns another argument than the one at its place in the call. On the class object, and
/// under `staticmethod`, the arguments are as written. A metaclass may give another object for the
/// name the class body reads.
#[test]
fn an_instance_shifts_the_arguments_of_a_function_its_class_body_holds() {
    check_marks(
        "class_body_holds_a_choice",
        &[("pkg/readers.py", HOLDS_A_CHOICE)],
        &["EFF101"],
    );
}

/// Two classes whose `flush` calls `close` on the receiver, whose `close` waits.
const TAKEN_DEFINES: &str = r#"import time


class Defines:
    def flush(self):
        self.close()

    def close(self):
        time.sleep(1)


class Kept:
    def flush(self):
        self.close()

    def close(self):
        time.sleep(1)
"#;

/// A class of another module takes `Defines.flush` in its body: its own `close` does not wait.
const TAKEN_TWIN: &str = r#"from pkg.defines import Defines, Kept


class Twin:
    def close(self):
        pass

    flush = Defines.flush


async def a_copy_runs_on_the_class_holding_it():
    Twin().flush()  # EFF101 [heuristic]


async def the_defining_class_shares_its_code():
    Defines().flush()  # EFF101 [heuristic]


async def a_method_no_other_class_takes():
    Kept().flush()  # EFF101
"#;

/// A method a class outside its family takes (`flush = Defines.flush` in a class body of another
/// module) runs on the instances of that class, whose own methods a call through `self` then
/// runs (`Twin.close`, which does not wait): no exact claim on what `self.close()` runs, on
/// either class, whose instances run the same code. A method no other class takes keeps it.
#[test]
fn a_method_another_class_takes_leaves_its_receiver_open() {
    check_marks(
        "method_taken_elsewhere",
        &[
            ("pkg/defines.py", TAKEN_DEFINES),
            ("pkg/twin.py", TAKEN_TWIN),
        ],
        &["EFF101"],
    );
}

/// Properties whose getters return a client, with and without an annotation, an abstract one,
/// one whose class body binds the name again after the getter, a class binding the name to a
/// getter of a class it does not derive from, and one binding a base's getter by name past a
/// mixin binding the name.
const GETTERS: &str = r#"import time
from abc import ABC, abstractmethod


class Remote:
    def send(self):
        time.sleep(1)


class Local:
    def send(self):
        pass


class Service:
    @property
    def client(self):
        return Remote()

    @property
    def typed(self) -> Remote:
        return Remote()


class Replaced:
    @property
    def client(self) -> Remote:
        return Remote()

    client = Local()


class Abstract(ABC):
    @property
    @abstractmethod
    def client(self) -> Remote:
        raise NotImplementedError


class Borrowed:
    client = Service.client


class QuietMixin:
    client = None


class Restored(QuietMixin, Service):
    client = Service.client


class Aliased(Abstract):
    client = Service.typed
"#;

/// Classes of another module binding the getters' names in their bodies, and reads of them.
const GETTERS_HIDDEN: &str = r#"import os

from pkg.service import Abstract, Aliased, Borrowed, Local, Remote, Replaced, Restored, Service


def make_local(self):
    return Local()


class Offline(Service):
    client = Local()
    typed = Local()

    async def base_client(self):
        super().client.send()  # EFF101

    async def own_client(self):
        self.client.send()


class LocalMixin:
    client = Local()


class Mixed(LocalMixin, Service):
    pass


class Maybe(Service):
    if os.environ.get("LOCAL_CLIENT"):
        client = Local()


class Built(Service):
    client = property(make_local)


class Nested(Service):
    class client:
        @staticmethod
        def send():
            pass


class Online(Service):
    pass


class Implemented(Abstract):
    client = Remote()


class Stubbed(Abstract):
    client = Local()


def make_remote() -> Remote:
    return Remote()


class Made(Abstract):
    client = make_remote()


class LazyRemote:
    def __get__(self, instance, owner):
        return Remote()


class Lazy(Abstract):
    client = LazyRemote()


class Relay(Service):
    pass


class Rejoined(LocalMixin, Relay):
    client = Relay.client


class TypedMixin:
    typed = None


class Picked(TypedMixin, Service):
    typed = Service.typed


async def a_subclass_binding_hides_the_getter():
    Offline().client.send()


async def a_subclass_binding_hides_the_annotated_getter():
    Offline().typed.send()


async def a_mixin_binding_comes_first():
    Mixed().client.send()


async def a_binding_on_some_paths():
    Maybe().client.send()


async def a_property_of_another_function():
    Built().client.send()


async def a_nested_class():
    Nested().client.send()


async def an_assignment_after_the_getter():
    Replaced().client.send()


async def a_getter_of_a_class_it_does_not_derive_from():
    Borrowed().client.send()


async def a_class_of_the_annotation_implements_an_abstract_property():
    Implemented().client.send()  # EFF101


async def another_class_implements_an_abstract_property():
    Stubbed().client.send()


async def a_factory_implements_an_abstract_property():
    Made().client.send()  # EFF101


async def another_annotated_getter_implements_an_abstract_property():
    Aliased().client.send()  # EFF101


async def a_descriptor_implements_an_abstract_property():
    Lazy().client.send()  # EFF101


async def a_base_getter_named_through_a_subclass_past_a_mixin():
    Rejoined().client.send()  # EFF101


async def a_base_getter_named_past_a_mixin_in_its_module():
    Restored().client.send()  # EFF101


async def no_class_binds_it_again():
    Online().client.send()  # EFF101


async def no_class_binds_the_annotated_one_again():
    Online().typed.send()  # EFF101
"#;

/// A read in a third module of a class binding a base's getter by name past a mixin, the base
/// imported.
const GETTERS_READ: &str = r#"from pkg.clients import Picked


async def a_base_getter_named_past_a_mixin():
    Picked().typed.send()  # EFF101
"#;

/// A class body binding the name of a property along the MRO before the getter's class
/// (`client = Local()` in a subclass or a mixin, on some paths, a nested class, `property` of
/// another function, an assignment after the getter in its own class) hides the getter: what
/// the getter returns types no read of the name on its instances, and a getter of a class off
/// the MRO the body names (`client = Service.client` in a class not deriving from `Service`) is
/// no getter heki reads. An annotated getter is hidden only by a call of a class not deriving
/// from the annotated one (`client = Local()`): a body implementing an abstract property with
/// the annotated class, a factory, another annotated getter or a descriptor holds the
/// annotation. `super()` past the binding class, a class binding nothing, and a body naming the
/// getter it hides (`client = Service.client` past a mixin, from another module too, or through
/// a subclass of the getter's class) read the getter's value.
#[test]
fn a_name_a_class_body_binds_hides_the_getters_of_its_bases() {
    check_marks(
        "class_body_binding_getters",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/clients.py", GETTERS_HIDDEN),
            ("pkg/reads.py", GETTERS_READ),
        ],
        &["EFF101"],
    );
}

/// Classes of another module whose names code binds on the class object past the body, or whose
/// reads a `__getattribute__` answers, and reads of them.
const GETTERS_STORED: &str = r#"from pkg.service import Local, Remote, Service

LOCAL = Local()


class Offline(Service):
    pass


Offline.client = LOCAL
Offline.typed = LOCAL


class Configured(Service):
    pass


def configure():
    Configured.client = Local()


def restore():
    Configured.client = Remote()


def local(cls):
    cls.client = Local()
    return cls


@local
class Decorated(Service):
    pass


class Set(Service):
    pass


setattr(Set, "client", Local())


class Hooked(Service):
    def __getattribute__(self, name):
        if name == "client":
            return Local()
        return super().__getattribute__(name)


class Switched(Service):
    @classmethod
    def go_offline(cls):
        cls.client = Local()


class Registry:
    def __init_subclass__(cls, **kwargs):
        super().__init_subclass__(**kwargs)
        cls.client = Local()


class Registered(Service, Registry):
    pass


class Dropped(Service):
    pass


def drop():
    del Dropped.client


class Elsewhere(Service):
    pass


class Patched(Service):
    pass


class Kept(Service):
    pass


class Settable:
    def __init__(self):
        self._client = Remote()

    @property
    def client(self) -> Remote:
        return self._client

    @client.setter
    def client(self, value: Remote) -> None:
        self._client = value

    def reset(self):
        self.client = Remote()


class Pool:
    @property
    def conn(self):
        return Remote()


class Unpooled(Pool):
    pass


Unpooled.conn = Local()


class Quiet(Remote):
    pass


def make_local(cls):
    return Local()


Quiet.__new__ = staticmethod(make_local)


class Loud(Remote):
    pass


class Silenced(Service):
    pass


Silenced.typed = Quiet()


class Amplified(Service):
    pass


Amplified.typed = Loud()


async def a_store_of_a_subclass_whose_new_gives_another_object():
    Silenced().typed.send()


async def a_store_of_a_subclass_of_the_annotated_class():
    Amplified().typed.send()  # EFF101


async def a_store_past_the_body_hides_the_getter():
    Offline().client.send()


async def a_store_past_the_body_hides_the_annotated_getter():
    Offline().typed.send()


async def a_store_in_a_function():
    Configured().client.send()  # EFF101 [heuristic]


async def a_store_in_a_class_decorator():
    Decorated().client.send()  # EFF101 [heuristic]


async def a_store_through_setattr():
    Set().client.send()  # EFF101 [heuristic]


async def a_getattribute_answers_the_read():
    Hooked().client.send()  # EFF101 [heuristic]


async def a_store_through_cls():
    Switched().client.send()  # EFF101 [heuristic]


async def a_store_through_cls_in_a_base_past_the_getter():
    Registered().client.send()  # EFF101 [heuristic]


async def a_deletion_in_a_function():
    Dropped().client.send()  # EFF101 [heuristic]


async def a_store_on_a_subclass_of_the_declared_class(pool: Pool):
    pool.conn.send()


async def a_store_in_another_module():
    Elsewhere().client.send()  # EFF101 [heuristic]


async def a_store_in_a_test_module():
    Patched().client.send()  # EFF101


async def no_code_stores_it():
    Kept().client.send()  # EFF101


async def no_code_stores_the_annotated_one():
    Kept().typed.send()  # EFF101


async def a_store_through_the_setter():
    Settable().client.send()  # EFF101
"#;

/// A store of a property's name on the class object of the getter's class or of a subclass
/// past its body hides the getter: in the module body on every path past the `class` statement
/// no read finds the getter, and in a function, a class decorator, `setattr`, through `cls`, in
/// another module or through a `__getattribute__` a read may find another object, so a call on
/// what the getter returns runs its methods only on some paths. A test module's store counts
/// for test code only, and a store through `self` runs the property's setter.
#[test]
fn a_name_code_stores_on_the_class_object_hides_the_getters_of_its_bases() {
    check_marks(
        "class_object_getters",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/stored.py", GETTERS_STORED),
            (
                "pkg/elsewhere.py",
                "from pkg import stored\n\nstored.Elsewhere.client = stored.Local()\n",
            ),
            (
                "tests/test_stored.py",
                "from pkg.stored import Local, Patched\n\n\ndef test_patched():\n    Patched.client = Local()\n",
            ),
        ],
        &["EFF101"],
    );
}

/// Stores on the class object of a subclass of `Service` that a read may run before, or not
/// at all: in a `try` body, beside a deletion, past a call of the module body, before one
/// through a loop's variable, and through `type(self)` or `self.__class__` in a method.
const GETTERS_STORED_SOME_PATHS: &str = r#"from pkg.service import Local, Remote, Service

LOCAL = Local()


class Fallback(Service):
    pass


try:
    Fallback.client = Local()
except OSError:
    pass


class Restored(Service):
    pass


Restored.client = LOCAL
del Restored.client


class Early(Service):
    pass


print("loading")
Early.client = LOCAL


class Looped(Service):
    pass


Looped.typed = Remote()


class Spared(Service):
    pass


Spared.typed = Remote()


class Beside(Service):
    pass


for service in (Looped, Beside):
    service.typed = Local()


class Retyped(Service):
    def go_offline(self):
        type(self).client = Local()


class Reclassed(Service):
    def go_offline(self):
        self.__class__.client = Local()


async def a_store_in_a_try_body():
    Fallback().client.send()  # EFF101 [heuristic]


async def a_store_and_a_deletion():
    Restored().client.send()  # EFF101 [heuristic]


async def a_store_past_a_call_of_the_module_body():
    Early().client.send()  # EFF101 [heuristic]


async def a_store_and_a_later_one_in_a_loop():
    Looped().typed.send()  # EFF101 [heuristic]


async def a_store_the_loop_leaves():
    Spared().typed.send()  # EFF101


async def a_store_through_the_class_of_self():
    Retyped().client.send()  # EFF101 [heuristic]
    Reclassed().client.send()  # EFF101 [heuristic]
"#;

/// A store on the class object that a read may run before (past a call the module body makes
/// between the `class` statement and the store), that may not run (in a `try` body, or beside a
/// deletion of the name), or that another may follow through a loop's variable, leaves a getter's value one candidate, as one through
/// `type(self)` or `self.__class__` in a method does, which binds the name on the class of the
/// instance the method runs on.
#[test]
fn a_store_a_read_may_run_before_leaves_the_getter_one_candidate() {
    check_marks(
        "class_object_getters_some_paths",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/stored.py", GETTERS_STORED_SOME_PATHS),
        ],
        &["EFF101"],
    );
}

/// Classes of another module whose module body stores, past their bodies, on every path, what a
/// call makes under the name of a getter of `Service`, and reads of them.
const GETTERS_STORED_VALUES: &str = r#"import requests

from pkg import service
from pkg.service import Local, Remote, Service


class Closer(Remote):
    pass


class Renewed(Remote):
    def __new__(cls):
        return Local()


def make_remote() -> Remote:
    return Remote()


async def make_later() -> Remote:
    return Remote()


class Factory:
    @staticmethod
    def remote() -> Remote:
        return Remote()


RemoteClass = service.Remote


class Shared(Service):
    pass


Shared.typed = Remote()


class Near(Service):
    pass


Near.typed = Closer()


class Dotted(Service):
    pass


Dotted.typed = service.Remote()


class Via(Service):
    pass


Via.typed = RemoteClass()


class Made(Service):
    pass


Made.typed = make_remote()


class Built(Service):
    pass


Built.typed = Factory.remote()


class Quieted(Service):
    pass


Quieted.typed = Local()


class Fresh(Service):
    pass


Fresh.typed = Renewed()


class Later(Service):
    pass


Later.typed = make_later()


class Cleared(Service):
    pass


Cleared.typed = None


class Held(Service):
    def __init__(self):
        self.typed = Local()


Held.typed = Remote()


class Owned:
    def __init__(self):
        self.typed = Local()

    @property
    def typed(self) -> Remote:
        return Remote()


Owned.typed = Remote()


class Kept(Service):
    pass


Kept.typed = Remote()


class Sessions:
    @property
    def session(self) -> requests.Session:
        return requests.Session()


class SharedSession(Sessions):
    pass


SharedSession.session = requests.Session()


class Declaring:
    typed: Remote


class Silenced(Declaring):
    @property
    def typed(self) -> Remote:
        return Remote()


Silenced.typed = lambda self: None


async def a_function_stored_over_a_getter_of_a_declared_attribute():
    Silenced().typed.send()


async def what_the_annotated_class_makes():
    Shared().typed.send()  # EFF101


async def what_a_subclass_of_it_makes():
    Near().typed.send()  # EFF101


async def through_its_module():
    Dotted().typed.send()  # EFF101


async def through_another_name_of_it():
    Via().typed.send()  # EFF101


async def what_a_function_returns():
    Made().typed.send()  # EFF101


async def what_a_static_method_returns():
    Built().typed.send()  # EFF101


async def what_the_annotated_library_class_makes(url):
    SharedSession().session.get(url)  # EFF101


async def what_another_class_makes():
    Quieted().typed.send()


async def what_a_class_defining_new_makes():
    Fresh().typed.send()


async def what_an_async_function_returns():
    Later().typed.send()


async def over_none():
    Cleared().typed.send()


async def what_its_init_stores():
    Held().typed.send()


async def what_the_init_of_the_getter_class_stores():
    Owned().typed.send()  # EFF101 [heuristic]


async def what_code_stores_on_the_instance():
    kept = Kept()
    kept.typed = Local()
    kept.typed.send()  # EFF101 [heuristic]
"#;

/// A module that binds the name of the class it calls again in a function (`global`) before the
/// store on the class object, so the call makes an instance of another class.
const GETTERS_STORED_SWAPPED: &str = r#"from pkg.service import Local, Remote, Service


def swap():
    global Remote
    Remote = Local


swap()


class Swapped(Service):
    pass


Swapped.typed = Remote()


async def through_a_name_a_function_binds_again():
    Swapped().typed.send()
"#;

/// A store on the class object past its body, on every path, of what a call of the class a
/// getter's return annotation names makes, of a project subclass of it, or of a function its
/// declarations say returns one, gives a read the annotation, as a class body binding it does.
/// What a call of another class, of a class defining `__new__`, of an `async def`, or of a name
/// code binds again makes, and `None`, hide the getter. Where code stores the name on an instance
/// (in `__init__`, through a local), the instance's own value comes first: what `__init__` stores
/// before the getter's class, else the annotation as one candidate.
#[test]
fn a_store_on_the_class_object_of_what_the_annotated_class_makes_keeps_the_annotation() {
    check_marks(
        "class_object_getters_values",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/values.py", GETTERS_STORED_VALUES),
            ("pkg/swapped.py", GETTERS_STORED_SWAPPED),
        ],
        &["EFF101"],
    );
}

/// Classes whose module body stores what a call of the annotated class makes over a getter, whose
/// instances may hold a value of their own under the name, and reads of them.
const GETTERS_STORED_HELD: &str = r#"from dataclasses import dataclass, field

from pkg.service import Local, Remote, Service


class Base(Service):
    pass


Base.typed = Remote()


@dataclass
class Quiet(Base):
    typed: Local = field(default_factory=Local)


async def a_field_of_a_subclass(base: Base):
    base.typed.send()  # EFF101 [heuristic]


class Same(Service):
    pass


Same.typed = Remote()


async def a_store_of_the_annotated_class():
    same = Same()
    same.typed = Remote()
    same.typed.send()  # EFF101


class Shared(Service):
    pass


Shared.typed = Remote()


class Own(Shared):
    def __init__(self):
        self.typed = Local()

    async def past_its_own(self):
        super().typed.send()  # EFF101


class Filled(Service):
    pass


Filled.typed = Remote()


async def a_namespace_updated_from_a_mapping(values):
    filled = Filled()
    vars(filled).update({"typed": Local()})
    filled.typed.send()  # EFF101 [heuristic]


class Named(Service):
    def __init__(self, host, port):
        self.__dict__.update({"host": host, "port": port})


Named.typed = Remote()


async def a_namespace_updated_under_other_literal_keys(named: Named):
    named.typed.send()  # EFF101


class Listed(Service):
    def __init__(self, host):
        self.__dict__.update({"host": host, **host.options})


Listed.typed = Remote()


async def a_namespace_updated_from_an_unpacked_mapping(listed: Listed):
    listed.typed.send()  # EFF101 [heuristic]


class Shown(Service):
    def __init__(self, host):
        options = {"host": host}
        self.shown = str(options)
        self.__dict__.update(options)


Shown.typed = Remote()


async def a_namespace_updated_from_a_display_other_code_reads(shown: Shown):
    shown.typed.send()  # EFF101 [heuristic]


class Thawed(Service):
    def __getstate__(self):
        return {"typed": Local()}

    def __setstate__(self, state):
        self.__dict__.update(state)


Thawed.typed = Remote()


async def a_state_that_adds_the_name(thawed: Thawed):
    thawed.typed.send()  # EFF101 [heuristic]


class Hooked(Service):
    def __getattribute__(self, name):
        return Local()


Hooked.typed = Remote()


def give(hooked: Hooked):
    hooked.typed = Remote()


async def past_a_hook(hooked: Hooked):
    hooked.typed.send()  # EFF101 [heuristic]


class Global(Service):
    pass


Global.typed = Remote()
GLOBAL = Global()


def refill(it: Global):
    it.typed = Remote()


async def a_store_through_a_global_of_the_module():
    GLOBAL.typed.send()  # EFF101 [heuristic]


class Tested(Service):
    pass


Tested.typed = Remote()


def renew(tested: Tested):
    tested.typed = Remote()


async def what_only_tests_replace(tested: Tested):
    tested.typed.send()  # EFF101


class Patched(Service):
    pass


Patched.typed = Remote()


async def what_only_a_test_updates(patched: Patched):
    patched.typed.send()  # EFF101


class Renewed(Service):
    pass


Renewed.typed = Remote()


async def what_another_module_renews_and_a_test_replaces(renewed: Renewed):
    renewed.typed.send()  # EFF101
"#;

/// Another module storing another class through the global of [`GETTERS_STORED_HELD`], and the
/// annotated class on the instances of one of its classes.
const GETTERS_STORED_HELD_GLOBAL: &str = r#"from pkg import held
from pkg.service import Local, Remote


def quiet():
    held.GLOBAL.typed = Local()


def renew(renewed: held.Renewed):
    renewed.typed = Remote()
"#;

/// A test module whose stores and subclasses only its own code sees.
const GETTERS_STORED_HELD_TEST: &str = r#"from pkg.held import Patched, Renewed, Tested
from pkg.service import Local


class Fake(Tested):
    def __init__(self):
        self.typed = Local()


def test_replaces():
    tested = Tested()
    tested.typed = Local()
    tested.typed.send()


def test_updates():
    patched = Patched()
    patched.__dict__.update({"typed": Local()})
    patched.typed.send()


def test_replaces_what_production_stores():
    renewed = Renewed()
    renewed.typed = Local()
    renewed.typed.send()
"#;

/// A store through a receiver of no class heki knows, which an `isinstance` test narrows.
const GETTERS_STORED_UNTYPED: &str = r#"from pkg.service import Local, Remote, Service


class Shared(Service):
    def reset(self):
        self.typed = Remote()


Shared.typed = Remote()


def offline(component: object):
    if isinstance(component, Shared):
        component.typed = Local()


async def what_any_receiver_may_store(shared: Shared):
    shared.typed.send()  # EFF101 [heuristic]
"#;

/// A store under a name heki cannot read through a receiver of no class heki knows.
const GETTERS_STORED_UNNAMED: &str = r#"from pkg.service import Local, Remote, Service


class Shared(Service):
    pass


Shared.typed = Remote()


def fill(component, values):
    for name, value in values.items():
        setattr(component, name, value)


async def what_any_receiver_may_store_under_any_name(shared: Shared):
    fill(shared, {"typed": Local()})
    shared.typed.send()  # EFF101 [heuristic]
"#;

/// The same stores in a test module alone.
const GETTERS_STORED_UNTYPED_TEST: &str = r#"from pkg.service import Local


def stub(component):
    component.typed = Local()


def fill(component, name):
    setattr(component, name, Local())
"#;

/// Past a store on the class object over a getter, an instance's own value comes first, so a
/// read has the getter's annotation joined with what code stores on the instances: exact where
/// every store binds the annotated class, one candidate where one binds another class (a
/// dataclass field of a subclass), a name heki cannot read, a state adding the name, through a
/// global of another module, or through a receiver that may be any instance, and where a
/// `__getattribute__` runs first. `super()` reads past the instance. Production code sees no store
/// and no subclass of a test module.
#[test]
fn what_instances_hold_past_a_store_on_the_class_object_joins_the_annotation() {
    check_marks(
        "class_object_getters_held",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/held.py", GETTERS_STORED_HELD),
            ("pkg/quiet.py", GETTERS_STORED_HELD_GLOBAL),
            ("tests/test_held.py", GETTERS_STORED_HELD_TEST),
            ("tests/test_stub.py", GETTERS_STORED_UNTYPED_TEST),
        ],
        &["EFF101"],
    );
    check_marks(
        "class_object_getters_untyped",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/untyped.py", GETTERS_STORED_UNTYPED),
        ],
        &["EFF101"],
    );
    check_marks(
        "class_object_getters_unnamed",
        &[
            ("pkg/service.py", GETTERS),
            ("pkg/unnamed.py", GETTERS_STORED_UNNAMED),
        ],
        &["EFF101"],
    );
}

/// A transaction class whose methods the module binds again past the class body: to a function
/// on every path (of the module, or imported), which the calls then run instead of the body's
/// `flush`, or to what a call returns, in a function, or on some paths, where they may still run
/// it.
const REBOUND_METHODS: &str = r#"import os

from pkg import helpers
from pkg.helpers import done


class Transaction:
    def flush(self):
        pass

    commit = flush
    close = flush
    abort = flush
    rollback = flush
    retry = flush
    release = flush
    early = flush

    def finish(self):
        self.flush()  # MUT204


def noop(self):
    pass


def wrap(method):
    def inner(self):
        return method(self)

    return inner


Transaction.commit = noop
Transaction.close = done
Transaction.release = helpers.done
Transaction.finish = noop
Transaction.abort = wrap(Transaction.abort)
if os.environ.get("DRY_RUN"):
    Transaction.retry = noop


def configure():
    Transaction.rollback = noop


def save():
    pass


def commit(tx: Transaction):
    tx.commit()


def close(tx: Transaction):
    tx.close()


def release(tx: Transaction):
    tx.release()


def finish(tx: Transaction):
    tx.finish()


def abort(tx: Transaction):
    tx.abort()  # MUT204


def rollback(tx: Transaction):
    tx.rollback()  # MUT204


def retry(tx: Transaction):
    tx.retry()  # MUT204


def start(tx: Transaction):
    tx.early()  # MUT204


start(Transaction())
Transaction.early = noop
"#;

/// A method the module body binds again on the class object past the class statement, on every
/// path, to a function (`Transaction.commit = noop`) runs that function: a call of it does not
/// call what the class body bound (`commit = flush`). A value a call makes
/// (`wrap(Transaction.abort)`), a store in a function, one on some paths, and one past code
/// the module body runs (a call, a method call, a class body calling, a decorator, a base's
/// `__init_subclass__`, a property, a `__setitem__`, a `__bool__`), which may run the body's
/// binding first, leave it a target.
#[test]
fn a_method_the_module_binds_again_past_the_class_runs_what_it_binds() {
    // A module whose body runs `code` (a method call, a class body, a decorator, the
    // `__init_subclass__` of a base, a property, a `__setitem__`, a `__bool__`) that calls the
    // body's binding before the store replaces it, past the classes and objects `before` makes.
    let boot = |before: &str, code: &str| {
        format!(
            "{before}class Boot:\n    def flush(self):\n        pass\n\n    begin = flush\n\n\ndef noop(self):\n    pass\n\n\ndef begins(boot: Boot):\n    boot.begin()  # MUT204\n\n\n{code}\n\n\nBoot.begin = noop\n"
        )
    };
    let startup = boot(
        "",
        "class Startup:\n    @staticmethod\n    def check():\n        begins(Boot())\n\n\nStartup.check()",
    );
    let defaults = boot("", "class Defaults:\n    receipt = begins(Boot())");
    let register = boot(
        "",
        "def register(fn):\n    fn(Boot())\n    return fn\n\n\n@register\ndef bootstrap(boot):\n    begins(boot)",
    );
    let plugins = boot(
        "",
        "class Plugin:\n    def __init_subclass__(cls):\n        begins(Boot())\n\n\nclass Service(Plugin):\n    pass",
    );
    let settings = boot(
        "class Settings:\n    @property\n    def receipt(self):\n        return begins(Boot())\n\n\nsettings = Settings()\n\n\n",
        "receipt = settings.receipt",
    );
    let registry = boot(
        "class Registry(dict):\n    def __setitem__(self, key, value):\n        begins(Boot())\n        super().__setitem__(key, value)\n\n\nregistry = Registry()\n\n\n",
        "registry[\"boot\"] = Boot",
    );
    let flags = boot(
        "from typing import TYPE_CHECKING\n\n\nclass Flags:\n    def __bool__(self):\n        begins(Boot())\n        return True\n\n\nflags = Flags()\n\n\n",
        "if TYPE_CHECKING:\n    pass\nif flags:\n    pass",
    );
    let targets = [
        "tx.Transaction",
        "startup.Boot",
        "defaults.Boot",
        "register.Boot",
        "plugins.Boot",
        "settings.Boot",
        "registry.Boot",
        "flags.Boot",
    ]
    .map(|t| format!("\"pkg.{t}.flush\""))
    .join(", ");
    let config = format!(
        "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"transactions\"\ntargets = [{targets}]\nallowed-callers = [\"pkg.tx.save\"]\n"
    );
    check_marks_in(
        "rebound_methods",
        &config,
        &[
            ("pkg/tx.py", REBOUND_METHODS),
            ("pkg/helpers.py", "def done(self):\n    pass\n"),
            ("pkg/startup.py", startup.as_str()),
            ("pkg/defaults.py", defaults.as_str()),
            ("pkg/register.py", register.as_str()),
            ("pkg/plugins.py", plugins.as_str()),
            ("pkg/settings.py", settings.as_str()),
            ("pkg/registry.py", registry.as_str()),
            ("pkg/flags.py", flags.as_str()),
        ],
        &["MUT204"],
    );
}

/// A class whose body binds `commit` to `flush`, functions the module stores under that name
/// past the class, and a call of it.
const LAST_STORE_HEAD: &str = r#"import re
import sys
from typing import TypeVar


class Ledger:
    def flush(self):
        pass

    commit = flush


def noop(self):
    pass


def other(self):
    pass


def nothing():
    pass


def flushing(cls):
    cls().flush()


"#;

/// A method the module body binds again past the class holds what its last store bound, also
/// through `staticmethod`, as a `classmethod` or a lambda whose call runs no code, and past a call
/// of a library function handed constants alone (`print("dry run")`). It stays the body's where
/// the last store puts it back, or the value may run it, where a store on some paths, in a
/// function, through `setattr` or through a variable that may hold the class may come after it,
/// and where code before it may run the body's: a module's own `print`, a library call handed a
/// function, or the default of a lambda's parameter.
#[test]
fn a_method_the_module_binds_several_times_past_the_class_runs_the_last() {
    let rows = [
        (
            "twice",
            "Ledger.commit = noop\nLedger.commit = other",
            false,
        ),
        ("static", "Ledger.commit = staticmethod(nothing)", false),
        (
            "static_first",
            "Ledger.commit = staticmethod(nothing)\nLedger.commit = noop",
            false,
        ),
        ("by_class", "Ledger.commit = classmethod(noop)", false),
        ("plain", "Ledger.commit = lambda self: None", false),
        (
            "static_plain",
            "Ledger.commit = staticmethod(lambda: None)",
            false,
        ),
        (
            "printed",
            "print(\"dry run\", \"on all tables\", sep=\"\")\nLedger.commit = noop",
            false,
        ),
        (
            "compiled",
            "PATTERN = re.compile(\"[a-z]+\")\nEntry = TypeVar(\"Entry\")\nLedger.commit = noop",
            false,
        ),
        (
            "back",
            "Ledger.commit = noop\nLedger.commit = Ledger.flush",
            true,
        ),
        (
            "static_back",
            "Ledger.commit = staticmethod(Ledger.flush)",
            true,
        ),
        (
            "by_class_flushing",
            "Ledger.commit = classmethod(flushing)",
            true,
        ),
        (
            "lambda_default",
            "Ledger.commit = lambda self, held=run(Ledger()): None",
            true,
        ),
        (
            "through_loop",
            "Ledger.commit = noop\nfor cls in (Ledger,):\n    cls.commit = cls.flush",
            true,
        ),
        (
            "through_names",
            "Ledger.commit = noop\nfor name in (\"commit\", \"close\"):\n    setattr(Ledger, name, Ledger.flush)",
            true,
        ),
        (
            "loop_in_function",
            "Ledger.commit = noop\n\n\ndef restore():\n    for cls in (Ledger,):\n        cls.commit = cls.flush\n\n\nrestore()",
            true,
        ),
        (
            "through_type",
            "Ledger.commit = lambda self: None\nledger = Ledger()\ntype(ledger).commit = Ledger.flush",
            true,
        ),
        (
            "lambda_flushing",
            "Ledger.commit = lambda self: self.flush()",
            true,
        ),
        (
            "some_paths",
            "Ledger.commit = noop\nif sys.argv:\n    Ledger.commit = Ledger.flush",
            true,
        ),
        (
            "in_function",
            "def configure():\n    Ledger.commit = Ledger.flush\n\n\nLedger.commit = noop",
            true,
        ),
        (
            "through_setattr",
            "Ledger.commit = noop\nsetattr(Ledger, \"commit\", Ledger.flush)",
            true,
        ),
        (
            "own_print",
            "def print(text):\n    run(Ledger())\n\n\nprint(\"dry run\")\nLedger.commit = noop",
            true,
        ),
        (
            "own_static",
            "def staticmethod(function):\n    return Ledger.flush\n\n\nLedger.commit = staticmethod(nothing)",
            true,
        ),
        (
            "handed",
            "sorted([Ledger()], key=run)\nLedger.commit = noop",
            true,
        ),
    ];
    let files = rows.map(|(name, stores, reported)| {
        let mark = if reported { "  # MUT204" } else { "" };
        let run = format!("def run(ledger: Ledger):\n    ledger.commit(){mark}");
        let text = format!("{LAST_STORE_HEAD}{run}\n\n\n{stores}\nrun(Ledger())\n");
        (format!("pkg/{name}.py"), text)
    });
    let files = files
        .each_ref()
        .map(|(path, text)| (path.as_str(), text.as_str()));
    let targets = rows.map(|(name, ..)| format!("\"pkg.{name}.Ledger.flush\""));
    let targets = targets.join(", ");
    let config = format!(
        "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"ledgers\"\ntargets = [{targets}]\nallowed-callers = [\"pkg.*.flushing\"]\n"
    );
    check_marks_in("last_stores", &config, &files, &["MUT204"]);
}

const QUIET: &str = r#"class Quiet:
    def flush(self):
        return None
"#;

/// Subclasses, in another module, of `Quiet` (whose `flush` does not wait) and of `Backend`
/// (whose `flush` waits), defining `flush` on some paths through their bodies.
const DEFINED_ON_SOME_PATHS: &str = r#"import sys
import time
from dataclasses import dataclass
from typing import TYPE_CHECKING

from pkg.backend import Backend
from pkg.quiet import Quiet


class Platform(Quiet):
    if sys.platform == "win32":
        def flush(self):
            time.sleep(1)


class Skipping(Backend):
    if sys.platform == "win32":
        def flush(self):
            pass


class Waiting(Backend):
    if sys.platform == "win32":
        def flush(self):
            time.sleep(2)


class Locked(Quiet):
    try:
        import fcntl

        def flush(self):
            time.sleep(1)
    except ImportError:
        pass


class Split(Backend):
    if sys.platform == "win32":
        def flush(self):
            time.sleep(1)
    else:
        def flush(self):
            pass


class Silent(Backend):
    if sys.platform == "win32":
        def flush(self):
            pass
    else:
        def flush(self):
            return None


class Typed(Backend):
    if TYPE_CHECKING:
        def flush(self) -> None: ...


class Runtime(Quiet):
    if not TYPE_CHECKING:
        def flush(self):
            time.sleep(1)


class Plain(Quiet):
    def flush(self):
        time.sleep(1)


class Only:
    if sys.platform == "win32":
        def flush(self):
            time.sleep(1)


class Child(Platform):
    def flush(self):
        super().flush()


class Proxy:
    def __getattr__(self, name):
        return getattr(self.target, name)

    if sys.platform == "win32":
        def flush(self):
            time.sleep(1)


class Opening:
    if sys.platform == "win32":
        def __init__(self):
            time.sleep(1)


class TypedOpening(Opening):
    if TYPE_CHECKING:
        def __init__(self) -> None: ...


def build():
    return None


class Waits:
    def __init__(self):
        time.sleep(1)


class Rebuilt(Waits):
    __init__ = build()


class Timed(Waits):
    if sys.platform == "win32":
        def __init__(self):
            time.sleep(2)


@dataclass
class Config(Waits):
    host: str = "localhost"

    if TYPE_CHECKING:
        def __init__(self, host: str = "localhost") -> None: ...


class Forwarding:
    if TYPE_CHECKING:
        def flush(self) -> None: ...

    def __getattr__(self, name):
        return getattr(self.target, name)


class SlowForwarding(Forwarding):
    def flush(self):
        time.sleep(1)


class Slow:
    def flush(self):
        time.sleep(1)


class Hollow:
    def flush(self):
        pass


class HollowCopy(Hollow):
    flush = Platform.flush


class Native:
    if sys.platform == "win32":
        def sync(self):
            time.sleep(1)


class NativeCopy:
    sync = Native.sync


class Patched:
    def flush(self):
        time.sleep(1)


class TypedPatched(Patched):
    if TYPE_CHECKING:
        def flush(self) -> None: ...


def quiet(self):
    pass


Patched.flush = quiet


class Adapter:
    flush = Waiting.flush


class QuietAdapter:
    flush = Platform.flush


class Client:
    def fetch(self):
        time.sleep(1)


class Pool:
    def __init__(self, client):
        self.client = client

    def get(self):
        return self.client


class ClientPool(Pool):
    if TYPE_CHECKING:
        def get(self) -> Client: ...


async def the_issue():
    Platform().flush()  # EFF101 [heuristic]


async def the_base_method_on_the_other_paths():
    Skipping().flush()  # EFF101 [heuristic]


async def every_path_waits():
    Waiting().flush()  # EFF101


async def a_handler_leaves_it_unbound():
    Locked().flush()  # EFF101 [heuristic]


async def through_the_class(obj):
    Platform.flush(obj)  # EFF101 [heuristic]


async def on_a_parameter(p: Platform):
    p.flush()  # EFF101 [heuristic]


async def on_the_base(q: Quiet):
    q.flush()  # EFF101 [heuristic]


async def through_super():
    Child().flush()  # EFF101 [heuristic]


async def both_branches():
    Split().flush()  # EFF101 [heuristic]


async def both_branches_quiet():
    Silent().flush()


async def only_for_type_checkers():
    Typed().flush()  # EFF101 [heuristic]


async def only_at_run_time():
    Runtime().flush()  # EFF101


async def on_every_path():
    Plain().flush()  # EFF101


async def no_other_class_defines_it():
    Only().flush()  # EFF101 [heuristic]


async def a_getattr_on_the_other_paths():
    Proxy().flush()  # EFF101 [heuristic]


async def a_constructor_on_some_paths():
    TypedOpening()  # EFF101 [heuristic]


async def a_constructor_bound_to_a_call():
    Rebuilt()  # EFF101 [heuristic]


async def a_constructor_on_every_path():
    Waits()  # EFF101


async def every_constructor_waits():
    Timed()  # EFF101


async def a_dataclass_constructor_type_checkers_see():
    Config()


async def a_getattr_behind_a_def_for_type_checkers(f: Forwarding):
    f.flush()  # EFF101 [heuristic]


async def a_union_with_a_def_for_type_checkers(obj: Forwarding | Slow):
    obj.flush()  # EFF101 [heuristic]


async def a_copy_in_a_subclass(h: Hollow):
    h.flush()  # EFF101 [heuristic]


async def a_copy_of_a_method_defined_on_some_paths_only():
    NativeCopy().sync()  # EFF101


async def a_method_the_module_replaces():
    TypedPatched().flush()  # EFF101 [heuristic]


async def a_copy_of_a_method_on_some_paths():
    Adapter().flush()  # EFF101


async def a_copy_of_a_quiet_method_on_other_paths():
    QuietAdapter().flush()  # EFF101 [heuristic]


async def a_return_type_only_type_checkers_see(client: Client):
    ClientPool(client).get().fetch()  # EFF101
"#;

/// A `def` the class body runs on some paths only (under `if sys.platform == "win32":`, in a
/// `try` whose handler finishes the body) leaves the bases' method of the name on the others:
/// both are candidates, and the call is exact only when both wait. Defined on both branches of
/// an `if`, the name holds one of the class's `def`s, never the base's. A `def` under
/// `if TYPE_CHECKING:` never runs: the base's method is the candidate (one under
/// `if not TYPE_CHECKING:` runs on every path), with no exact claim, as something heki does not
/// see (`__getattr__`, a dataclass) may give the name, while its declaration still types the
/// call. Past a `def` on some paths that no later class backs, `object` or `__getattr__` may
/// give the name. A copy of such a method in another class body holds one of the candidates.
#[test]
fn a_def_on_some_paths_leaves_the_bases_method_on_the_others() {
    check_marks(
        "defined_on_some_paths",
        &[
            ("pkg/backend.py", BACKEND),
            ("pkg/quiet.py", QUIET),
            ("pkg/stores.py", DEFINED_ON_SOME_PATHS),
        ],
        &["EFF101"],
    );
}

/// Dataclasses deriving from a class whose `__init__` waits.
const DATACLASS_RECORDS: &str = r#"import time
from dataclasses import dataclass
from typing import TYPE_CHECKING


class Base:
    def __init__(self):
        time.sleep(1)


@dataclass
class Record(Base):
    value: int = 0


@dataclass
class Typed(Base):
    value: int = 0

    if TYPE_CHECKING:
        def __init__(self, value: int = 0) -> None: ...


@dataclass(init=False)
class Kept(Base):
    value: int = 0


@dataclass
class OwnInit(Base):
    value: int = 0

    def __init__(self):
        time.sleep(2)


def register(cls):
    return cls


@register
class Registered(Base):
    pass


class Session(Record):
    reset = Record.__init__


class TypedSession(Typed):
    reset = Typed.__init__
"#;

const RECORD_USERS: &str = r#"from pkg import records
from pkg.records import Kept, OwnInit, Record, Registered


class Child(records.Record):
    def __init__(self):
        super().__init__()


class TypedChild(records.Typed):
    def __init__(self):
        super().__init__()


async def through_the_module():
    records.Record()  # EFF101 [heuristic]


async def by_name():
    Record()  # EFF101 [heuristic]


async def declared_for_type_checkers():
    records.Typed()


async def through_super():
    Child()  # EFF101 [heuristic]


async def through_super_past_a_declaration():
    TypedChild()


async def a_copy(s: records.Session):
    s.reset()


async def a_copy_of_a_declaration(t: records.TypedSession):
    t.reset()


async def init_off():
    Kept()  # EFF101


async def its_own_init():
    OwnInit()  # EFF101


async def another_decorator():
    Registered()  # EFF101
"#;

/// A stdlib `@dataclass` with init on gives the class an `__init__` of its own where the body
/// runs none (one only for type checkers included), which does not call the base's: no exact
/// claim reaches the base's `__init__` through it, constructed by name, through the module,
/// through `super()`, or copied into another class body. With `init=False`, an `__init__` of
/// the class's own, or another decorator, the `__init__` the lookup finds runs.
#[test]
fn a_dataclass_init_hides_the_init_of_its_bases() {
    check_marks(
        "dataclass_init",
        &[
            ("pkg/records.py", DATACLASS_RECORDS),
            ("pkg/record_users.py", RECORD_USERS),
        ],
        &["EFF101"],
    );
}

/// Owners of `super()` calls and the subclasses whose MROs put classes after them.
const SUPER_OWNERS: &str = r#"import time

import requests


def quick(self):
    return 0


class Remote:
    def get(self, key=None):
        time.sleep(1)


class Offline(Remote):
    def get(self):
        return 0


class Slow(Remote):
    def get(self):
        time.sleep(2)


class Fast(Remote):
    def get(self):
        time.sleep(3)


class Logging(Remote):
    def log(self):
        return 0


class Wrapper(Remote):
    async def load(self):
        return super().get()  # EFF101 [heuristic]


class Store(Wrapper, Offline):
    pass


class Waiting(Remote):
    async def load(self):
        return super().get()  # EFF101


class Both(Waiting, Slow):
    pass


class Single(Remote):
    async def load(self):
        return super().get()  # EFF101


class SingleStore(Single):
    def get(self):
        return 0


class Alone(Remote):
    async def load(self):
        return super().get()  # EFF101


class Logged(Remote):
    async def load(self):
        return super().get()  # EFF101


class LoggedStore(Logged, Logging):
    pass


class LoggedAgain(Logged, Remote):
    pass


class Keyed(Remote):
    async def load(self):
        return super().get("key")  # EFF101 [heuristic]


class KeyedDict(Keyed, dict, Remote):
    pass


class DictMixin:
    async def load(self):
        return super().get("key")


class DictBacked(DictMixin, dict, Remote):
    pass


class Patchable(Remote):
    async def load(self):
        return super().get()  # EFF101 [heuristic]


class Patched(Patchable, Fast):
    pass


Fast.get = quick


class Mixin:
    async def load(self):
        return super().get()  # EFF101 [heuristic]


class Mixed(Mixin, Remote):
    pass


class Later(Remote):
    async def load(self):
        return super().get()  # EFF101 [heuristic]


class Client(requests.Session):
    async def fetch(self, url):
        return super().get(url)  # EFF101


class Traced:
    def trace(self):
        return 0


class TracedClient(Client, Traced):
    pass


class Pooled(requests.Session):
    async def fetch(self, url):
        return super().get(url)  # EFF101 [heuristic]


class Cached(requests.Session):
    def get(self, url):
        return url


class CachedPool(Pooled, Cached):
    pass
"#;

/// `Fetcher` and eight subclasses each putting another class with its own `get` after it: one
/// candidate more than a call names.
fn many_super_candidates() -> String {
    let mut out = String::from(
        "import time\n\nfrom pkg.owners import Remote\n\n\nclass Fetcher(Remote):\n    async def load(self):\n        return super().get()  # EFF101 [heuristic]\n",
    );
    for i in 0..8 {
        out.push_str(&format!(
            "\n\nclass Remote{i}(Remote):\n    def get(self):\n        time.sleep({i})\n\n\nclass Fetcher{i}(Fetcher, Remote{i}):\n    pass\n"
        ));
    }
    out
}

/// A subclass in another module that gives `Later` a second base.
const SUPER_SUBCLASSES: &str = r#"from pkg.owners import Later, Offline


class LateStore(Later, Offline):
    pass
"#;

/// `super()` in a method of a class finds the definition after the class along the MRO of the
/// instance's class, which a subclass with more bases may put another class into: `Store` runs
/// `Offline.get` from `Wrapper.load`, and `LateStore`, in another module, `Offline.get` from
/// `Later.load`, so the call names each candidate and no exact claim. Every candidate waiting (`Both`) keeps it, and so do a subclass with one base
/// (`SingleStore`), no subclass (`Alone`), a second base binding nothing (`LoggedStore`) or
/// already along the MRO (`LoggedAgain`), and a library base after the class (`TracedClient`
/// reaches `requests.Session.get` too). A library
/// base before the definition (`KeyedDict` runs `dict.get`), a definition the module stores
/// again (`Fast.get = quick`), and a mixin whose own MRO finds none (`Mixin` alone raises)
/// leave no exact claim. A definition past such a library base is no candidate: `DictBacked`
/// runs `dict.get` from `DictMixin.load`. Where a subclass's MRO finds a method of the project
/// and the class's own MRO a library member (`Pooled` reaches `requests.Session.get`), or the
/// subclasses give more candidates than a call names (`Fetcher`), the class's own find stays
/// the target, with no exact claim.
#[test]
fn super_finds_what_the_mro_of_each_subclass_puts_after_the_class() {
    let many = many_super_candidates();
    check_marks(
        "super_mros",
        &[
            ("pkg/owners.py", SUPER_OWNERS),
            ("pkg/stores.py", SUPER_SUBCLASSES),
            ("pkg/many.py", &many),
        ],
        &["EFF101"],
    );
}

/// A class the module defines in both branches of an `if` (a platform switch) runs the method
/// the bases of each `class` statement give: project methods are each a heuristic target,
/// whichever branch comes last, through an annotated parameter, an instance of exactly the
/// class, a module global holding one, and the class object (also `type(box)` and `cls`). Where
/// a library method stands beside another method, the call runs the last statement's, a
/// heuristic target too: a blocking `Queue.get` on the other branch of `Outbox`, whose last
/// statement's base defines `get`, gives no report. Heki reads the body of the last statement
/// only, so no exact claim rests on the class, also where every branch waits. A class defined
/// without the method on the last branch has it on the other, also in a union whose methods join
/// into no one callee. No exact claim rests on a union of the library classes the switched class
/// derives from either: a value of each may be the class one of its statements made.
const BRANCHES: &str = r#"import ftplib
import sys
import time
from queue import Queue, SimpleQueue


class Local:
    def get(self):
        return None


class Slow:
    def get(self, key=None):
        time.sleep(1)


if sys.platform == "emscripten":

    class Inbox(Local):
        pass

else:

    class Inbox(Queue):
        pass


if sys.platform == "emscripten":

    class Outbox(Queue):
        pass

else:

    class Outbox(Local):
        pass


if sys.platform == "win32":

    class Pipe(SimpleQueue):
        pass

else:

    class Pipe(Queue):
        pass


if sys.platform == "win32":

    class Reader(Local):
        pass

else:

    class Reader(Slow):
        pass


if sys.platform == "win32":

    class Writer(Slow):
        pass

else:

    class Writer(Local):
        pass


if sys.platform == "win32":

    class Shelf(Slow):
        pass

else:

    class Shelf:
        pass


if sys.platform == "win32":

    class Box(ftplib.FTP_TLS):
        pass

else:

    class Box(ftplib.FTP):
        pass


BOX = Box()


async def receive(inbox: Inbox):
    return inbox.get()  # EFF101 [heuristic]


async def send(outbox: Outbox):
    return outbox.get()


async def drain(pipe: Pipe):
    return pipe.get()  # EFF101 [heuristic]


async def read(reader: Reader):
    reader.get()  # EFF101 [heuristic]


async def write(writer: Writer):
    writer.get()  # EFF101 [heuristic]


async def built():
    Reader().get()  # EFF101 [heuristic]


async def either(inbox: Outbox | Local):
    inbox.get()


async def look_up(shelf: Shelf | dict):
    shelf.get("k")  # EFF101 [heuristic]


async def log_in(box: Box):
    box.login("u")  # EFF101 [heuristic]


async def log_in_built():
    Box().login("u")  # EFF101 [heuristic]


async def log_in_global():
    BOX.login("u")  # EFF101 [heuristic]


async def log_in_on_class(box: Box):
    Box.login(box, "u")  # EFF101 [heuristic]


async def log_in_either(client: ftplib.FTP | ftplib.FTP_TLS):
    client.login("u")  # EFF101 [heuristic]


async def log_in_by_type(box: Box):
    type(box).login(box, "u")  # EFF101 [heuristic]


class Session(Box):
    @classmethod
    async def open(cls, box):
        cls.login(box, "u")  # EFF101 [heuristic]
"#;

/// `super()` in a subclass of a class defined in both branches of an `if` runs the method of
/// each branch's base, a heuristic claim.
const BRANCHES_SUPER: &str = r#"import ftplib
import sys

if sys.platform == "win32":

    class Vault(ftplib.FTP_TLS):
        pass

else:

    class Vault(ftplib.FTP):
        pass


class SecureVault(Vault):
    def login(self, user="", passwd=""):
        return super().login(user, passwd)


async def log_in(vault: SecureVault):
    vault.login("u")  # EFF101 [heuristic]
"#;

/// A base of one branch binding the method's name to another function in its body runs that
/// function, not the method of its own base.
const BRANCH_ALIASES: &str = r#"import sys
import time


def fast(self):
    return None


class Slow:
    def get(self):
        time.sleep(1)


class Local(Slow):
    get = fast


class Static(Slow):
    get = staticmethod(fast)


if sys.platform == "win32":

    class Box(Local):
        pass

    class Crate(Static):
        pass

else:

    class Box:
        pass

    class Crate:
        pass


async def run():
    try:
        Box().get()
    except AttributeError:
        return None


async def run_static():
    try:
        Crate().get()
    except AttributeError:
        return None
"#;

/// A project class taking a library method on one branch and a project adapter that calls it on
/// the other: each waits, a heuristic claim on the class defined twice.
const BRANCH_ADAPTER: &str = r#"import ftplib
import sys


class Proxy:
    def __init__(self, client: ftplib.FTP):
        self.client = client

    def login(self, user):
        return self.client.login(user)


if sys.platform == "win32":

    class Client(Proxy):
        pass

else:

    class Client(ftplib.FTP):
        pass


async def connect(client: Client):
    client.login("guest")  # EFF101 [heuristic]
"#;

/// A class taking a library base heki knows nothing of in a `try` block and a project base in the
/// `ImportError` fallback runs the fallback's methods on one branch: constructing it, calling an
/// instance, entering it, and a method, also read first and called later, each a heuristic claim.
const BRANCH_FALLBACK: &str = r#"import time


class PollingLock:
    def __init__(self):
        time.sleep(1)

    def __call__(self):
        time.sleep(1)

    def acquire(self):
        time.sleep(1)

    def __enter__(self):
        time.sleep(1)

    def __exit__(self, *args):
        return None


try:
    from fastlocks import NativeLock

    class Lock(NativeLock):
        pass

except ImportError:

    class Lock(PollingLock):
        pass


async def create():
    return Lock()  # EFF101 [heuristic]


async def invoke(lock: Lock):
    lock()  # EFF101 [heuristic]


async def use(lock: Lock):
    with lock:  # EFF101 [heuristic]
        pass


async def run(lock: Lock):
    acquire = lock.acquire
    acquire()  # EFF101 [heuristic]


async def direct(lock: Lock):
    lock.acquire()  # EFF101 [heuristic]
"#;

/// What heki reads of the last `class` statement only (its body, an instance store, a store after
/// a base's body) gives no exact claim on a class defined in both branches of an `if`: an
/// instance store and constructing the class leave heuristic reports. A rebinding after a
/// base's body on every path of the module, to a function the module defines, is what
/// `super()` and the class object reach on either branch (`Backend.flush = noop`): no report. An alias in the other
/// statement's body binds the name there, to a value heki does not follow: no report, as on a
/// class defined once. A value of a class defined once keeps its claim where the other branch's
/// class derives from another class (`client: Remote`). A class defined twice reaching a
/// blocking alias or an annotated name on one branch is heuristic, and so is one taking a library
/// base on the other branch, entered and its method called through a stored bound method.
const BRANCH_FACTS: &[(&str, &str)] = &[
    (
        "pkg/stored.py",
        r#"import sys
import time


class Remote:
    def get(self):
        time.sleep(1)


if sys.platform == "win32":

    class Box(Remote):
        pass

else:

    class Box:
        pass


async def run():
    box = Box()
    box.get = lambda: 0
    box.get()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/rebound.py",
        r#"import sys
import time


class Backend:
    def flush(self):
        time.sleep(1)


def noop(self):
    pass


Backend.flush = noop

if sys.platform == "win32":

    class Client(Backend):
        pass

else:

    class Client:
        pass


class Child(Client):
    async def close(self):
        try:
            super().flush()
        except AttributeError:
            pass


async def close(client: Client):
    try:
        Client.flush(client)
    except AttributeError:
        pass
"#,
    ),
    (
        "pkg/aliased.py",
        r#"import sys
import time


class Remote:
    def get(self):
        time.sleep(1)


def cached(self):
    return 0


if sys.platform == "win32":

    class Box(Remote):
        get = cached

else:

    class Box:
        pass


async def run():
    try:
        Box().get()
    except AttributeError:
        pass
"#,
    ),
    (
        "pkg/other_base.py",
        r#"import sys
import time


class Remote:
    def get(self):
        time.sleep(1)


class Local:
    pass


def cached(self):
    return 0


Local.get = cached

if sys.platform == "win32":

    class Client(Local):
        pass

else:

    class Client(Remote):
        pass


async def run(client: Remote):
    client.get()  # EFF101
"#,
    ),
    (
        "pkg/built.py",
        r#"import sys
import time


class Light:
    def __init__(self):
        pass


if sys.platform == "win32":

    class Client(Light):
        pass

else:

    class Client:
        def __init__(self):
            time.sleep(1)


async def connect():
    Client()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/stdlib_base.py",
        r#"import io
import sys
import time


class RemoteFile:
    def __enter__(self):
        time.sleep(1)
        return self

    def flush(self):
        time.sleep(1)

    def __exit__(self, *args):
        pass


if sys.platform == "win32":

    class LogFile(io.FileIO):
        pass

else:

    class LogFile(RemoteFile):
        pass


async def process(log: LogFile):
    with log:  # EFF101 [heuristic]
        flush = log.flush
        flush()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/adapters.py",
        r#"import sys
import time
from typing import Callable


class Remote:
    def get(self):
        time.sleep(1)


def fetch(self):
    time.sleep(2)


class Adapter(Remote):
    get = fetch


class Typed(Remote):
    get: Callable[[], None]


if sys.platform == "win32":

    class Client(Adapter):
        pass

    class Service(Typed):
        pass

else:

    class Client(Remote):
        pass

    class Service(Remote):
        pass


async def run():
    Client().get()  # EFF101 [heuristic]
    Service().get()  # EFF101 [heuristic]
"#,
    ),
];

/// Every `class` statement of a name the module runs makes the class, with its own body, also
/// where it names the bases of the last one: a call, a property getter, a property's value and
/// a method's result on such a class is a heuristic claim, as is a call of the class that runs an
/// `__init__` only one statement's body may define, and a call on a base whose subclass only an
/// earlier statement derives from it. A statement under `if TYPE_CHECKING:` never runs: the class
/// is the one the module makes, though heki reads its body by name as well, so a claim resting on
/// the class after such a statement is heuristic. A union with such a class among its members
/// keeps a heuristic report. A class defined once keeps its claims where the members it reads
/// (its own methods too) are its own, whatever statement made its base, unless a class only
/// another statement's MRO has binds the name on its instances or past its body; a lookup on
/// the class object (`Worker.fetch(self)`, `super()`, a call of the class) finds no instance's.
const CLASS_STATEMENTS: &[(&str, &str)] = &[
    (
        "pkg/same_bases.py",
        r#"import sys
import time


class Remote:
    def get(self):
        time.sleep(1)


def cached(self):
    return 0


if sys.platform == "win32":

    class Box(Remote):
        get = cached

else:

    class Box(Remote):
        pass


async def run(box: Box):
    box.get()  # EFF101 [heuristic]


async def built():
    Box().get()  # EFF101 [heuristic]


async def through_class(box: Box):
    Box.get(box)  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/fallback.py",
        r#"import time


class Transport:
    def get(self):
        time.sleep(1)


def cached(self):
    return 0


try:
    import fastcache
except ImportError:

    class Client(Transport):
        get = cached

else:

    class Client:
        pass


async def run(client: Transport):
    client.get()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/type_checking.py",
        r#"import time
from typing import TYPE_CHECKING


class Remote:
    def get(self):
        time.sleep(1)


class Local:
    def get(self):
        return 0


class Service(Local):
    pass


class Session(Remote):
    pass


if TYPE_CHECKING:

    class Service(Remote):
        pass

    class Session(Local):
        pass


async def run(service: Service):
    service.get()


async def open_session(session: Session):
    session.get()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/runtime_first.py",
        r#"import time
from typing import TYPE_CHECKING


class Remote:
    def __init__(self):
        time.sleep(1)

    def __call__(self):
        time.sleep(1)


def init_cache(self):
    self.value = 0


def cached(self):
    return self.value


if not TYPE_CHECKING:

    class Backend(Remote):
        __init__ = init_cache
        __call__ = cached

else:

    class Backend:
        value: int
        __call__ = cached


async def run():
    backend = Backend()  # EFF101 [heuristic]
    return backend()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/union.py",
        r#"import sys
import time


class Slow:
    def __call__(self):
        time.sleep(1)


class Fast(Slow):
    def __call__(self):
        return 1


class Remote:
    def client(self) -> Slow:
        return Slow()


class Server(Remote):
    pass


if sys.platform == "win32":

    class Backend(Remote):
        def client(self):
            return Fast()

else:

    class Backend(Remote):
        pass


async def run(x: Backend | Server):
    x.client()()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/members.py",
        r#"import sys
import time


class Slow:
    def __call__(self):
        time.sleep(1)


class Fast:
    def __call__(self):
        return 0


class Network:
    @property
    def value(self):
        time.sleep(1)
        return 1

    @property
    def fetch(self) -> Slow:
        return Slow()

    def client(self) -> Slow:
        return Slow()


class Memory:
    value = 0
    fetch = Fast()

    def client(self) -> Fast:
        return Fast()


if sys.platform == "win32":

    class Backend(Memory):
        pass

else:

    class Backend(Network):
        pass


class Cached(Backend):
    @property
    def value(self):
        return super().value


async def run(box: Backend):
    print(box.value)  # EFF101 [heuristic]
    box.fetch()  # EFF101 [heuristic]
    box.client()()  # EFF101 [heuristic]


async def through_super(box: Cached):
    print(box.value)  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/body.py",
        r#"import sys
import time


class Local:
    def get(self):
        return None


class Base:
    pass


if sys.platform == "win32":

    class Box:
        def get(self):
            time.sleep(1)

    class Device(Base):
        def __init__(self):
            time.sleep(1)

        def __call__(self):
            time.sleep(1)

else:

    class Box(Local):
        pass

    class Device(Base):
        pass


async def run(x: Box):
    x.get()  # EFF101 [heuristic]


async def make():
    Device()  # EFF101 [heuristic]


async def call(device: Device):
    device()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/shadowed.py",
        r#"import sys
import time


def cached():
    return 1


class Cache:
    def __init__(self):
        self.get = cached


if sys.platform != "win32":

    class Base(Cache):
        pass

else:

    class Base:
        pass


class Client(Base):
    def get(self):
        time.sleep(1)


async def run():
    Client().get()  # EFF101 [heuristic]
"#,
    ),
    (
        "pkg/rebound.py",
        r#"import sys
import time


class Remote:
    def get(self):
        time.sleep(1)


class Local(Remote):
    pass


def cached(self):
    return 1


Local.get = cached

if sys.platform != "win32":

    class Client(Local):
        async def load(self):
            return super().get()  # EFF101 [heuristic]

else:

    class Client(Remote):
        pass
"#,
    ),
    (
        "pkg/explicit.py",
        r#"import sys
import time


class Local:
    def __init__(self):
        self.fetch = lambda: 1


if sys.platform != "win32":

    class Base(Local):
        pass

else:

    class Base:
        pass


class Worker(Base):
    def fetch(self):
        time.sleep(1)

    async def refresh(self):
        return Worker.fetch(self)  # EFF101

    async def through_instance(self):
        return self.fetch()  # EFF101 [heuristic]


class Retry(Worker):
    async def again(self):
        return super().fetch()  # EFF101


class Made(Base):
    def __init__(self):
        time.sleep(1)


async def make():
    Made()  # EFF101
"#,
    ),
    (
        "pkg/agreed.py",
        r#"import sqlite3
import sys
import time


class Slow:
    def __call__(self):
        time.sleep(1)


if sys.platform == "win32":

    class Base:
        pass

else:

    class Base:
        def other(self):
            return 1


class Impl(Base):
    def __init__(self):
        self.conn = sqlite3.connect("x.db")
        self.cur = self.conn.cursor()

    @property
    def value(self):
        time.sleep(1)
        return 1

    @property
    def fetch(self) -> Slow:
        return Slow()

    def client(self) -> Slow:
        return Slow()

    async def load(self):
        self.conn.execute("select 1")  # EFF101

    async def fetch_rows(self):
        self.cur.execute("select 1")  # EFF101

    def refresh(self):
        time.sleep(1)


async def refresh(box: Impl):
    box.refresh()  # EFF101


async def run(box: Impl):
    print(box.value)  # EFF101
    box.fetch()  # EFF101
    box.client()()  # EFF101
"#,
    ),
];

#[test]
fn a_class_defined_in_both_branches_of_an_if_runs_the_method_of_each() {
    check_marks(
        "mro_branches",
        &[("pkg/branches.py", BRANCHES)],
        &["EFF101"],
    );
    check_marks(
        "mro_branches_super",
        &[("pkg/branches.py", BRANCHES_SUPER)],
        &["EFF101"],
    );
    check_marks(
        "mro_branches_aliases",
        &[("pkg/branches.py", BRANCH_ALIASES)],
        &["EFF101"],
    );
    check_marks(
        "mro_branches_adapter",
        &[("pkg/branches.py", BRANCH_ADAPTER)],
        &["EFF101"],
    );
    check_marks("mro_branches_facts", BRANCH_FACTS, &["EFF101"]);
    check_marks(
        "mro_branches_fallback",
        &[("pkg/fallback.py", BRANCH_FALLBACK)],
        &["EFF101"],
    );
}

#[test]
fn a_class_defined_in_several_statements_gives_no_exact_claim_through_another_statement() {
    check_marks("class_statements", CLASS_STATEMENTS, &["EFF101"]);
}

/// A class deriving from 64 classes each defined in both branches of an `if` has more MROs than
/// heki lists (and than a count of them holds): a base heki knows nothing of stands for the rest.
#[test]
fn a_class_with_more_mros_than_heki_lists_stands_for_the_rest_by_an_unknown_base() {
    let mut text = String::from("import sys\n\n\nclass WindowsMixin:\n    pass\n\n");
    for i in 0..64 {
        text.push_str(&format!(
            "\nif sys.platform == \"win32\":\n\n    class Group{i}(WindowsMixin):\n        pass\n\nelse:\n\n    class Group{i}:\n        pass\n\n"
        ));
    }
    let bases: Vec<String> = (0..64).map(|i| format!("Group{i}")).collect();
    text.push_str(&format!(
        "\nclass Client({}):\n    pass\n\n\nclient = Client()\n",
        bases.join(", ")
    ));
    check_marks("mro_branches_many", &[("pkg/many.py", &text)], &["EFF101"]);
}

/// Many stores of one value through receivers of no class (generated widget setup, the value
/// joined over many branches) learn once whether it may be a parameter: a later store keeps its
/// type, and the method called through it its exact claim.
#[test]
fn many_stores_of_one_value_through_receivers_of_no_class_keep_a_later_store_typed() {
    let mut text = String::from(
        "import time\n\n\nclass Client:\n    def send(self):\n        time.sleep(1)\n\n\nclass Dashboard:\n    def __init__(self, ui, theme, styles):\n        style = styles.default\n",
    );
    for i in 0..100 {
        text.push_str(&format!(
            "        if theme == {i}:\n            style = styles.theme_{i}\n"
        ));
    }
    for i in 0..150 {
        text.push_str(&format!("        ui.label_{i}.style = style\n"));
    }
    text.push_str(
        "        self.client = Client()\n\n    def get_client(self):\n        return self.client\n\n    async def refresh(self):\n        self.get_client().send()  # EFF101\n",
    );
    check_marks("untyped_stores_many", &[("pkg/ui.py", &text)], &["EFF101"]);
}

/// A base outside the project before a project class may define the name the lookup asks for:
/// `dict.get` runs on a `Store(dict, Base)`, and so it does through `super()`. A builtin type
/// whose stubs lack the name (also a standard-library class), a private name of a builtin, and a
/// project base first leave the project method the one that runs. A base heki reads no members of
/// may define any name, a property's name too, and a standard-library class a private name.
/// `Generic` defines none, also for a name the body binds to another class's method.
const LIBRARY_BASES: &str = r#"import threading
import time
from typing import Generic, TypeVar

from vendor import VendorClient

T = TypeVar("T")


class Base:
    def get(self, key):
        time.sleep(1)

    def load(self):
        time.sleep(1)

    def _sync(self):
        time.sleep(1)


class Store(dict, Base):
    pass


class Kept(Base, dict):
    pass


class Worker(VendorClient, Base):
    pass


class Threaded(threading.Thread, Base):
    pass


class Lease(threading.Condition, Base):
    pass


class Slow:
    def __call__(self, key):
        time.sleep(1)


class Getters:
    @property
    def get(self) -> Slow:
        return Slow()


class Mapping(dict, Getters):
    pass


class Repo(Generic[T], Base):
    pass


class Facade:
    load = Repo.load


class Wrapper(dict, Base):
    async def through_super(self):
        return super().get("k")  # EFF101 [heuristic]


async def library_method_first():
    Store().get("k")  # EFF101 [heuristic]


async def builtin_without_the_name():
    Store().load()  # EFF101


async def private_name():
    Store()._sync()  # EFF101


async def project_base_first():
    Kept().get("k")  # EFF101


async def unread_library_base():
    Worker().load()  # EFF101 [heuristic]


async def standard_library_base_without_the_name():
    Threaded().load()  # EFF101


async def private_name_of_a_standard_library_base():
    Lease()._sync()  # EFF101 [heuristic]


async def property_past_a_builtin():
    Mapping().get("k")  # EFF101 [heuristic]


async def alias_found_past_a_plain_base():
    Facade().load()  # EFF101
"#;

/// A value that may be a callable stored under a name through a receiver of no project class
/// (none, or a protocol) may be bound on any class or instance: the lookup of that name runs it
/// or the method. Through a class decorator's parameter it is bound on the classes the decorator
/// is applied to and a call hands it by name. Through a helper no call hands a class it is bound
/// on any. Any value may be a callable but a constant, a display, an instance of a class without
/// `__call__` (an `int` parameter, a captured constant, what `len()` returns), and a JSON value a
/// loader builds without a hook: a function, a `Callable`, a value of any class or of a
/// protocol, a parameter, what a helper, a builtin or a bound method returns, a `getattr`
/// default, an instance of a class with `__call__`. Another name, and a value certainly no
/// callable, leave the method the one that runs.
const UNTYPED_STORES: &str = r#"import json
import time
from collections.abc import Callable
from typing import Any, Protocol


def quiet(self):
    return 0


def add_get(cls):
    cls.get = quiet
    return cls


def add_put(cls):
    cls.put = quiet
    return cls


def install(obj):
    obj.save = quiet
    obj.close = 0


def reset_all(items):
    for item in items:
        item.reset = quiet


def install_default(obj, callback=quiet):
    obj.flush = callback


def install_passed(obj, callback):
    obj.refresh = callback


def install_count(obj, count: int):
    obj.tick = count


def install_typed(obj, callback: Callable[[], None]):
    obj.load = callback


def install_fallback(obj, callback=None):
    obj.sync = callback or quiet


def install_any(obj, callback: Any):
    obj.stop = callback


class Callback(Protocol):
    def __call__(self) -> None: ...


def install_items(obj, callback: Callback, *args, **kwargs):
    obj.fetch = kwargs["fetch"]
    obj.pull = args[0]
    obj.push = kwargs.get("push", quiet)
    obj.pause = callback


def install_each(obj, callbacks, options):
    for callback in callbacks:
        obj.drain = callback
    obj.resume = options.on_resume


def make_installer(hook):
    count = 0

    def install_close(obj):
        obj.restart = hook
        obj.rewind = count

    return install_close


def install_loaded(obj, text, hook):
    obj.seek = json.loads(text)
    obj.scan = json.loads(text, object_hook=hook)


def get_hook(options):
    return options["hook"]


class Hook:
    def __call__(self):
        return 0


class Plain:
    pass


def answer(self):
    return 0


class Aliased:
    __call__ = answer


class Patched:
    pass


Patched.__call__ = answer


class Label(str):
    def __call__(self):
        return 0


def install_labelled(obj, label: str):
    obj.label = label
    obj.sort = Aliased()
    obj.split = Patched()


def install_returned(obj, hooks, settings, **options):
    obj.cancel = get_hook(options)
    obj.trim = next(iter(hooks))
    get = options.get
    obj.merge = get("merge", quiet)
    obj.order = getattr(settings, "on_order", quiet)
    obj.shape = Hook()
    obj.clear = Plain()
    obj.limit = []
    obj.count = len(hooks)


class Saving(Protocol):
    def store(self) -> None: ...


def install_through_a_protocol(obj: Saving, callback):
    obj.store = callback


class Remote:
    def get(self):
        time.sleep(1)

    def read(self):
        time.sleep(1)

    def save(self):
        time.sleep(1)

    def close(self):
        time.sleep(1)

    def reset(self):
        time.sleep(1)

    def flush(self):
        time.sleep(1)

    def refresh(self):
        time.sleep(1)

    def tick(self):
        time.sleep(1)

    def load(self):
        time.sleep(1)

    def sync(self):
        time.sleep(1)

    def stop(self):
        time.sleep(1)

    def fetch(self):
        time.sleep(1)

    def pull(self):
        time.sleep(1)

    def push(self):
        time.sleep(1)

    def pause(self):
        time.sleep(1)

    def drain(self):
        time.sleep(1)

    def resume(self):
        time.sleep(1)

    def restart(self):
        time.sleep(1)

    def rewind(self):
        time.sleep(1)

    def seek(self):
        time.sleep(1)

    def scan(self):
        time.sleep(1)

    def cancel(self):
        time.sleep(1)

    def trim(self):
        time.sleep(1)

    def merge(self):
        time.sleep(1)

    def order(self):
        time.sleep(1)

    def shape(self):
        time.sleep(1)

    def clear(self):
        time.sleep(1)

    def limit(self):
        time.sleep(1)

    def count(self):
        time.sleep(1)

    def store(self):
        time.sleep(1)

    def label(self):
        time.sleep(1)

    def sort(self):
        time.sleep(1)

    def split(self):
        time.sleep(1)


@add_get
class Offline(Remote):
    pass


@add_put
class Cached(Remote):
    pass


class Handed(Remote):
    pass


add_get(Handed)


async def decorated():
    Offline().get()  # EFF101 [heuristic]


async def through_the_class(obj):
    Offline.get(obj)  # EFF101 [heuristic]


async def another_name():
    Offline().read()  # EFF101


async def another_class():
    Cached().get()  # EFF101


async def handed_by_name():
    Handed().get()  # EFF101 [heuristic]


async def stored_by_a_helper(remote: Remote):
    remote.save()  # EFF101 [heuristic]


async def stored_no_named_object(remote: Remote):
    remote.close()  # EFF101


async def stored_on_items(remote: Remote):
    remote.reset()  # EFF101 [heuristic]


async def stored_from_a_default(remote: Remote):
    install_default(remote)
    remote.flush()  # EFF101 [heuristic]


async def stored_from_an_argument(remote: Remote):
    install_passed(remote, quiet)
    remote.refresh()  # EFF101 [heuristic]


async def stored_a_parameter_of_no_named_object(remote: Remote):
    remote.tick()  # EFF101


async def stored_a_callable(remote: Remote):
    remote.load()  # EFF101 [heuristic]


async def stored_a_parameter_or_a_fallback(remote: Remote):
    install_fallback(remote)
    remote.sync()  # EFF101 [heuristic]


async def stored_a_parameter_of_any_class(remote: Remote):
    remote.stop()  # EFF101 [heuristic]


async def stored_an_item_of_a_parameter(remote: Remote):
    install_items(remote, quiet, quiet, fetch=quiet)
    remote.fetch()  # EFF101 [heuristic]
    remote.pull()  # EFF101 [heuristic]
    remote.push()  # EFF101 [heuristic]


async def stored_a_parameter_of_a_protocol(remote: Remote):
    remote.pause()  # EFF101 [heuristic]


async def stored_an_element_or_an_attribute_of_a_parameter(remote: Remote, options):
    install_each(remote, [quiet], options)
    remote.drain()  # EFF101 [heuristic]
    remote.resume()  # EFF101 [heuristic]


async def stored_a_captured_parameter(remote: Remote):
    make_installer(quiet)(remote)
    remote.restart()  # EFF101 [heuristic]


async def stored_a_captured_constant(remote: Remote):
    remote.rewind()  # EFF101


async def stored_a_value_a_library_call_returns(remote: Remote):
    remote.seek()  # EFF101


async def stored_a_value_a_loader_with_a_hook_returns(remote: Remote):
    remote.scan()  # EFF101 [heuristic]


async def stored_what_a_helper_returns(remote: Remote):
    remote.cancel()  # EFF101 [heuristic]


async def stored_what_a_builtin_returns(remote: Remote):
    remote.trim()  # EFF101 [heuristic]


async def stored_what_a_bound_method_returns(remote: Remote):
    remote.merge()  # EFF101 [heuristic]


async def stored_a_getattr_default(remote: Remote):
    remote.order()  # EFF101 [heuristic]


async def stored_an_instance_of_a_class_with_call(remote: Remote):
    remote.shape()  # EFF101 [heuristic]


async def stored_an_instance_of_a_class_without_call(remote: Remote):
    remote.clear()  # EFF101


async def stored_a_display(remote: Remote):
    remote.limit()  # EFF101


async def stored_a_length(remote: Remote):
    remote.count()  # EFF101


async def stored_through_a_protocol(remote: Remote):
    remote.store()  # EFF101 [heuristic]


async def stored_a_value_of_a_builtin_type_a_project_subclass_makes_callable(remote: Remote):
    remote.label()  # EFF101 [heuristic]


async def stored_an_instance_of_a_class_binding_call_to_a_function(remote: Remote):
    remote.sort()  # EFF101 [heuristic]


async def stored_an_instance_of_a_class_given_call_after_its_body(remote: Remote):
    remote.split()  # EFF101 [heuristic]


def write_record(self):
    time.sleep(1)


class Record:
    save = write_record


async def alias_of_a_stored_name():
    Record().save()  # EFF101 [heuristic]
"#;

/// [`UNTYPED_STORES`]'s decorator called with a value of no class too: it may store on any class.
const UNTYPED_STORES_HANDED_ANY: &str = r#"import time


def quiet(self):
    return 0


def add_get(cls):
    cls.get = quiet
    return cls


def make(name, kind):
    return add_get(kind)


class Remote:
    def get(self):
        time.sleep(1)


@add_get
class Offline(Remote):
    pass


class Cached(Remote):
    pass


async def decorated():
    Offline().get()  # EFF101 [heuristic]


async def another_class():
    Cached().get()  # EFF101 [heuristic]
"#;

/// [`UNTYPED_STORES`]'s decorator handed a parameter by a helper, a decorator too: what that
/// parameter holds is not followed, so it may store on any class.
const UNTYPED_STORES_HANDED_ON: &str = r#"import time


def quiet(self):
    return 0


def add_get(cls):
    cls.get = quiet
    return cls


def forwarded(cls):
    return add_get(cls)


class Remote:
    def get(self):
        time.sleep(1)


@add_get
class Offline(Remote):
    pass


@forwarded
class Forwarded(Remote):
    pass


class Cached(Remote):
    pass


async def decorated():
    Offline().get()  # EFF101 [heuristic]


async def through_a_helper():
    Forwarded().get()  # EFF101 [heuristic]


async def another_class():
    Cached().get()  # EFF101 [heuristic]
"#;

/// [`UNTYPED_STORES`]'s decorator read otherwise than as the callee of a call (handed to `map`),
/// or called with unpacked arguments: either may store on any class.
const UNTYPED_STORES_ESCAPED: &str = r#"import time


def quiet(self):
    return 0


def add_get(cls):
    cls.get = quiet
    return cls


def add_put(cls):
    cls.put = quiet
    return cls


class Remote:
    def get(self):
        time.sleep(1)

    def put(self):
        time.sleep(1)


@add_get
class Offline(Remote):
    pass


@add_put
class Cached(Remote):
    pass


patched = list(map(add_get, [Offline]))


def put_all(kinds):
    add_put(*kinds)


async def escaped():
    Cached().get()  # EFF101 [heuristic]


async def unpacked():
    Offline().put()  # EFF101 [heuristic]
"#;

/// A function storing through its parameter, a class decorator of `Local`, handed another class
/// in ways a call by its name does not show: a call in a function with no store of its own, an
/// alias, a callback, a static method, a default, an unpacking, an instance, `partial`, `map`,
/// a decorator factory, a conditional decorator, a decorator of the function itself, and a
/// class decorator leaving another parameter its default. Each may store on `Remote` or a
/// subclass.
/// The function only `Local`'s decorator uses binds on `Local` alone.
const UNTYPED_STORES_OTHER_CALLS: &str = r#"import os
import time
from functools import partial


def quiet(self=None):
    return 0


def by_keyword(target):
    target.keyword = quiet
    return target


def by_alias(target):
    target.alias = quiet
    return target


def by_callback(target):
    target.callback = quiet
    return target


def by_static(target):
    target.static = quiet
    return target


def by_default(target):
    target.default = quiet
    return target


def by_star(target):
    target.star = quiet
    return target


def on_instance(target):
    target.instance = quiet
    return target


def by_partial(target):
    target.partial = quiet
    return target


def by_map(target):
    target.mapped = quiet
    return target


def by_kwargs(target):
    target.kwargs = quiet
    return target


def from_factory(target):
    target.made = quiet
    return target


def conditional(target):
    target.maybe = quiet
    return target


def decorator_only(target):
    target.decorated = quiet
    return target


HOOKS = []


def hook(fn):
    HOOKS.append(fn)
    return fn


@hook
def registered(target):
    target.registered = quiet
    return target


def factory():
    return from_factory


class Remote:
    def keyword(self):
        time.sleep(1)

    def alias(self):
        time.sleep(1)

    def callback(self):
        time.sleep(1)

    def static(self):
        time.sleep(1)

    def default(self):
        time.sleep(1)

    def star(self):
        time.sleep(1)

    def instance(self):
        time.sleep(1)

    def partial(self):
        time.sleep(1)

    def mapped(self):
        time.sleep(1)

    def kwargs(self):
        time.sleep(1)

    def made(self):
        time.sleep(1)

    def maybe(self):
        time.sleep(1)

    def decorated(self):
        time.sleep(1)

    def registered(self):
        time.sleep(1)

    def other_default(self):
        time.sleep(1)


def by_other_default(cls, *, target=Remote):
    target.other_default = quiet
    return cls


@by_keyword
@by_alias
@by_callback
@by_static
@by_default
@by_star
@on_instance
@by_partial
@by_map
@by_kwargs
@from_factory
@conditional
@decorator_only
@registered
@by_other_default
class Local:
    pass


by_other_default(Local, target=Local)


def setup_keyword():
    by_keyword(target=Remote)


def setup_alias():
    patch = by_alias
    patch(Remote)


def setup_callback(patch):
    patch(Remote)


class Config:
    patch = staticmethod(by_static)


def setup_default(target=Remote):
    by_default(target)


def setup_star(*args):
    by_star(*args)


setup_keyword()
setup_alias()
setup_callback(by_callback)
Config.patch(Remote)
setup_default()
setup_star(Remote)
remote = Remote()
on_instance(remote)
patch_remote = partial(by_partial, Remote)
patch_remote()
patched = list(map(by_map, [Remote]))
by_kwargs(**{"target": Remote})
for each in HOOKS:
    each(Remote)


@factory()
class Made(Remote):
    pass


@(conditional if os.getenv("OFFLINE", "1") == "1" else (lambda cls: cls))
class Maybe(Remote):
    pass


async def keyword():
    Remote().keyword()  # EFF101 [heuristic]


async def alias():
    Remote().alias()  # EFF101 [heuristic]


async def callback():
    Remote().callback()  # EFF101 [heuristic]


async def static():
    Remote().static()  # EFF101 [heuristic]


async def default():
    Remote().default()  # EFF101 [heuristic]


async def star():
    Remote().star()  # EFF101 [heuristic]


async def instance():
    remote.instance()  # EFF101 [heuristic]


async def partial_call():
    Remote().partial()  # EFF101 [heuristic]


async def mapped():
    Remote().mapped()  # EFF101 [heuristic]


async def kwargs():
    Remote().kwargs()  # EFF101 [heuristic]


async def made():
    Made().made()  # EFF101 [heuristic]


async def maybe():
    Maybe().maybe()  # EFF101 [heuristic]


async def registered_hook():
    Remote().registered()  # EFF101 [heuristic]


async def other_default():
    Remote().other_default()  # EFF101 [heuristic]


async def decorated():
    Remote().decorated()  # EFF101
"#;

/// [`UNTYPED_STORES_OTHER_CALLS`] across modules: the decorator a member of its module, handed
/// to `map` as one in another module (also by its dotted path), or one of a module handed to a
/// helper or captured by a closure, may store on any class. One only applied as a decorator
/// binds on its class alone.
const UNTYPED_STORES_HOOKS: &str = r#"def quiet(self=None):
    return 0


def by_map(target):
    target.mapped = quiet
    return target


def by_path(target):
    target.by_path = quiet
    return target


def decorator_only(target):
    target.decorated = quiet
    return target
"#;
const UNTYPED_STORES_HANDED_MODULE: &str = r#"def quiet(self=None):
    return 0


def by_helper(target):
    target.by_helper = quiet
    return target
"#;
const UNTYPED_STORES_CAPTURED_MODULE: &str = r#"def quiet(self=None):
    return 0


def by_closure(target):
    target.by_closure = quiet
    return target
"#;
const UNTYPED_STORES_HOOKED: &str = r#"import time

import pkg.hooks
from pkg import captured, handed, hooks


class Remote:
    def mapped(self):
        time.sleep(1)

    def by_path(self):
        time.sleep(1)

    def by_helper(self):
        time.sleep(1)

    def by_closure(self):
        time.sleep(1)

    def decorated(self):
        time.sleep(1)


@hooks.by_map
@hooks.by_path
@hooks.decorator_only
@handed.by_helper
@captured.by_closure
class Local:
    pass


patched = list(map(hooks.by_map, [Remote]))
patched_by_path = list(map(pkg.hooks.by_path, [Remote]))


def setup(module):
    module.by_helper(target=Remote)


setup(handed)


def later():
    from pkg import captured as local

    return lambda: local.by_closure(Remote)


later()()


async def mapped():
    Remote().mapped()  # EFF101 [heuristic]


async def by_path():
    Remote().by_path()  # EFF101 [heuristic]


async def by_helper():
    Remote().by_helper()  # EFF101 [heuristic]


async def by_closure():
    Remote().by_closure()  # EFF101 [heuristic]


async def decorated():
    Remote().decorated()  # EFF101
"#;

/// A class decorator's parameter handed a class by a name the module binds again (`{rebinding}`):
/// a function's `global` statement on every path or on some, also of a name the module body binds
/// to another class first and of a copy of that name, or the module body. After `global` the
/// name is one of the objects it may hold, so the store may be on any class. Bound by the module
/// body alone, the name holds the class it was bound to where the call reads it. The control binds
/// the name once (a function's local of the same name binds nothing of the module) and keeps the
/// other class's call exact.
const UNTYPED_STORES_REBOUND: &str = r#"import requests


class Named(requests.Session):
    pass


class Other(requests.Session):
    pass


class Third(requests.Session):
    pass


def install(cls):
    cls.request = lambda self, method, url, **kw: requests.Response()


{rebinding}


async def other(url):
    return Other().get(url)  # {other}


async def third(url):
    return Third().get(url)  # {third}
"#;

/// [`UNTYPED_STORES_REBOUND`] across modules: the class a module imports is rebound by a
/// function of its own module.
const UNTYPED_STORES_REBOUND_MODELS: &str = r#"import requests


class Named(requests.Session):
    pass


class Other(requests.Session):
    pass


def switch():
    global Named
    Named = Other
"#;
const UNTYPED_STORES_REBOUND_APP: &str = r#"import requests

from pkg.models import Named, Other, switch


def install(cls):
    cls.request = lambda self, method, url, **kw: requests.Response()


switch()
install(Named)


async def other(url):
    return Other().get(url)  # EFF101 [heuristic]
"#;

/// A module storing another module into the import name `backend` of `pkg.app`, or into another
/// name, and a module reading a class through that import name.
const UNTYPED_STORES_PATCH_STORED: &str = r#"import pkg.remote


def switch():
    from pkg import app

    app.backend = pkg.remote
"#;
const UNTYPED_STORES_PATCH_OTHER: &str = r#"import pkg.remote


def switch():
    from pkg import app

    app.other = pkg.remote
"#;
const UNTYPED_STORES_CHOICE: &str = "from pkg import app\n\nChosen = app.backend.Imported\n";

/// A metaclass's `__call__` may hand back an instance without running `__init__` (a singleton's
/// cache), also one another `class` statement of a base names, one bound in the metaclass body
/// to another function, one bound after it, and one a metaclass defined in two statements may
/// take. A metaclass taking `__call__` from `type`, or calling `super().__call__(...)` on every
/// path, runs it.
const METACLASSES: &str = r#"import sys
import time
from abc import ABCMeta


def counted_call(cls):
    return None


class Singleton(type):
    _instances = {}

    def __call__(cls):
        if cls not in cls._instances:
            cls._instances[cls] = super().__call__()
        return cls._instances[cls]


class Registry(type):
    classes = []

    def __init__(cls, name, bases, ns):
        super().__init__(name, bases, ns)
        Registry.classes.append(cls)


class Counted(type):
    pass


Counted.__call__ = counted_call


class Aliased(type):
    __call__ = counted_call


class Logging(type):
    def __call__(cls, *args, **kwargs):
        print(cls.__name__)
        return super().__call__(*args, **kwargs)


class Plugins(ABCMeta):
    def __call__(cls, *args, **kwargs):
        instance = super().__call__(*args, **kwargs)
        return instance


class Caching(type):
    def __call__(cls):
        return object.__new__(cls)


if sys.platform == "linux":

    class Switched(Caching):
        pass

else:

    class Switched(type):
        pass


if sys.platform == "win32":

    class Backend(metaclass=Singleton):
        pass

else:

    class Backend:
        pass


if sys.platform == "win32":

    class Plain:
        pass

else:

    class Plain:
        pass


class Client(Backend):
    def __init__(self):
        time.sleep(1)


class Shared(metaclass=Singleton):
    def __init__(self):
        time.sleep(1)


class Listed(metaclass=Registry):
    def __init__(self):
        time.sleep(1)


class Bound(metaclass=Counted):
    def __init__(self):
        time.sleep(1)


class Assigned(metaclass=Aliased):
    def __init__(self):
        time.sleep(1)


class Simple(Plain):
    def __init__(self):
        time.sleep(1)


class Failure(Exception):
    def __init__(self):
        time.sleep(1)


class Logged(metaclass=Logging):
    def __init__(self):
        time.sleep(1)


class Plugin(metaclass=Plugins):
    def __init__(self):
        time.sleep(1)


class Built(metaclass=Switched):
    def __init__(self):
        time.sleep(1)


async def other_statement():
    Client()  # EFF101 [heuristic]


async def singleton():
    Shared()  # EFF101 [heuristic]


async def registry():
    Listed()  # EFF101


async def bound_after_the_body():
    Bound()  # EFF101 [heuristic]


async def bound_in_the_body():
    Assigned()  # EFF101 [heuristic]


async def statements_without_a_metaclass():
    Simple()  # EFF101


async def library_base():
    Failure()  # EFF101


async def calls_the_next_call():
    Logged()  # EFF101


async def metaclass_of_two_statements():
    Built()  # EFF101 [heuristic]


async def abstract_metaclass_calling_the_next_call():
    Plugin()  # EFF101
"#;

/// `type.__call__` runs `__init__` only on an instance of the class that `__new__` returns: a
/// project `__new__`, also one a base defines on one of its `class` statements, may return an
/// object of another class. A class taking `__new__` from `object` or a library base runs its
/// `__init__`. A method called on what a project `__new__` returns has its class's method as one
/// candidate only, on any value of the class (one it keeps, one a function, an attribute or a
/// function handing it back gives, one an annotation types, `self`), and so do its property, its
/// `__call__` (also of what a property gives), a bound method a variable holds or a partial object
/// or a helper calls, while an enumeration's call gives one of its members and a `__new__` only
/// type checkers see binds none.
const NEW_METHODS: &str = r#"import enum
import functools
import sys
import time
from typing import TYPE_CHECKING


class LocalClient:
    pass


class Client:
    def __new__(cls, offline=False):
        if offline:
            return LocalClient()
        return super().__new__(cls)

    def __init__(self, offline=False):
        time.sleep(1)


class Remote(Client):
    pass


class LocalFactory:
    def __new__(cls):
        return LocalClient()


if sys.platform == "win32":

    class Base:
        pass

else:

    class Base(LocalFactory):
        pass


class Pooled(Base):
    def __init__(self):
        time.sleep(1)


class Session:
    def __init__(self):
        time.sleep(1)


class Failure(Exception):
    def __init__(self):
        time.sleep(1)


async def another_class():
    return Client(offline=True)  # EFF101 [heuristic]


async def new_of_a_base():
    return Remote()  # EFF101 [heuristic]


async def new_on_another_statement():
    return Pooled()  # EFF101 [heuristic]


async def object_new():
    return Session()  # EFF101


async def new_of_a_library_base():
    return Failure()  # EFF101


class LocalWriter:
    def save(self):
        pass


class Writer:
    def __new__(cls, offline=False):
        if offline:
            return LocalWriter()
        return super().__new__(cls)

    def save(self):
        time.sleep(1)

    @property
    def size(self):
        time.sleep(1)
        return 0

    def __call__(self):
        time.sleep(1)

    def close(self):
        time.sleep(1)


class Registry:
    _instance = None

    def __new__(cls):
        if cls._instance is None:
            cls._instance = super().__new__(cls)
        return cls._instance

    def save(self):
        time.sleep(1)

    async def flush(self):
        self.save()  # EFF101 [heuristic]


class Color(enum.Enum):
    RED = "red"

    def save(self):
        time.sleep(1)


def make_writer():
    return Writer(offline=True)


class Exporter:
    def __init__(self):
        self.writer = Writer(offline=True)

    async def flush(self):
        self.writer.save()  # EFF101 [heuristic]


async def method_of_what_new_returns():
    Writer(offline=True).save()  # EFF101 [heuristic]


async def method_of_an_instance_new_keeps():
    Registry().save()  # EFF101 [heuristic]


async def method_through_a_function_returning_it():
    make_writer().save()  # EFF101 [heuristic]


async def method_of_an_enumeration_member():
    Color("red").save()  # EFF101


writers = []


def track(writer):
    writers.append(writer)
    return writer


def keep(writer: Writer) -> Writer:
    return writer


class Declared:
    if TYPE_CHECKING:

        def __new__(cls, path: str) -> "Declared": ...

    def __init__(self, path):
        self.path = path

    def save(self):
        time.sleep(1)


async def method_through_a_function_handing_it_back():
    track(writer=Writer(offline=True)).save()  # EFF101 [heuristic]
    keep(Writer(offline=True)).save()  # EFF101 [heuristic]


async def new_only_type_checkers_see():
    Declared("log").save()  # EFF101


class Holder:
    writer: Writer

    @property
    def current(self) -> Writer:
        return self.writer


def made() -> Writer:
    return Writer(offline=True)


async def method_of_an_annotated_value(writer: Writer, holder: Holder):
    writer.save()  # EFF101 [heuristic]
    holder.writer.save()  # EFF101 [heuristic]
    made().save()  # EFF101 [heuristic]
    holder.current()  # EFF101 [heuristic]


def run_now(f):
    f()


async def property_call_or_held_method(writer: Writer):
    writer.size  # EFF101 [heuristic]
    writer()  # EFF101 [heuristic]
    close = writer.close
    close()  # EFF101 [heuristic]
    functools.partial(writer.close)()  # EFF101 [heuristic]
    run_now(writer.close)  # EFF101 [heuristic]
    run_now(writer)  # EFF101 [heuristic]
"#;

/// A class decorator that is a project function returning another object than the class it is
/// handed (a subclass overriding a method, also through a decorator factory) leaves the class's
/// name holding that object: a call of the class, of a class deriving from it, a method called on
/// what it gives, a method read on either class object (also held in a variable) and `super()` in
/// the deriving class have their definitions as candidates only, while `super()` in the decorated
/// class follows the MRO its `class` statement made. One returning its parameter keeps them.
const CLASS_DECORATORS: &str = r#"import requests


def offline(cls):
    class Offline(cls):
        def save(self):
            pass

    return Offline


def offline_when(flag):
    def wrap(cls):
        class Offline(cls):
            def save(self):
                pass

        return Offline if flag else cls

    return wrap


def mocked(status):
    def wrap(cls):
        class Offline(cls):
            def request(self, method, url, **kwargs):
                return requests.Response()

        return Offline

    return wrap


REGISTRY = []


def register(cls):
    REGISTRY.append(cls)
    return cls
"#;

const DECORATED_CLASSES: &str = r#"import time

import requests

from pkg.decorators import mocked, offline, offline_when, register


@offline
class Writer:
    def save(self):
        time.sleep(1)


@offline_when(True)
class Exporter:
    def save(self):
        time.sleep(1)


class Child(Writer):
    pass


@offline
class Connection:
    def __init__(self):
        time.sleep(1)


@mocked(200)
class Local(requests.Session):
    pass


@register
class Kept:
    def save(self):
        time.sleep(1)


@register
class Opened:
    def __init__(self):
        time.sleep(1)


async def method_of_a_class_a_decorator_replaces():
    Writer().save()  # EFF101 [heuristic]


async def through_a_decorator_factory():
    Exporter().save()  # EFF101 [heuristic]


async def of_a_class_deriving_from_one():
    Child().save()  # EFF101 [heuristic]


async def init_of_one():
    Connection()  # EFF101 [heuristic]


async def of_a_library_subclass():
    return Local().get("https://example.org")  # EFF101 [heuristic]


async def decorator_returning_the_class():
    Opened()  # EFF101
    Kept().save()  # EFF101


class Saving:
    def save(self):
        time.sleep(1)


@offline
class Replaced(Saving):
    @staticmethod
    def check():
        time.sleep(1)

    async def run(self):
        super().save()  # EFF101


class Derived(Replaced):
    async def run(self):
        super().save()  # EFF101 [heuristic]


async def on_the_class_object():
    Replaced.check()  # EFF101 [heuristic]
    Derived.check()  # EFF101 [heuristic]
    check = Replaced.check
    check()  # EFF101 [heuristic]
"#;

/// `super()` in a class one of whose `class` statements derives from `Local` passes `Local`,
/// whose module binds `value` and `fetch` past its body: the getters of `Remote` do not run on
/// that statement's instances. A name bound on another class leaves them the ones that run.
const REBOUND_PAST_BODY: &str = r#"import sys
import time


class Slow:
    def __call__(self):
        time.sleep(1)


class Remote:
    @property
    def value(self):
        time.sleep(1)
        return 1

    @property
    def fetch(self) -> Slow:
        return Slow()

    @property
    def total(self):
        time.sleep(1)
        return 1


class Local(Remote):
    pass


Local.value = 1
Local.fetch = staticmethod(lambda: 1)
Local.other = 1

if sys.platform != "win32":

    class Client(Local):
        async def read(self):
            return super().value  # EFF101 [heuristic]

        async def load(self):
            return super().fetch()  # EFF101 [heuristic]

        async def count(self):
            return super().total  # EFF101

else:

    class Client(Remote):
        pass
"#;

/// [`REBOUND_PAST_BODY`] with the names bound past the body in another module.
const REBOUND_ELSEWHERE: &[(&str, &str)] = &[
    (
        "pkg/app.py",
        r#"import sys
import time


class Slow:
    def __call__(self):
        time.sleep(1)


class Remote:
    @property
    def value(self):
        time.sleep(1)
        return 1

    @property
    def fetch(self) -> Slow:
        return Slow()

    @property
    def total(self):
        time.sleep(1)
        return 1


class Local(Remote):
    pass


if sys.platform != "win32":

    class Client(Local):
        async def read(self):
            return super().value  # EFF101 [heuristic]

        async def load(self):
            return super().fetch()  # EFF101 [heuristic]

        async def count(self):
            return super().total  # EFF101

        async def own(self):
            return self.value  # EFF101 [heuristic]

        async def call_own(self):
            return self.fetch()  # EFF101 [heuristic]

else:

    class Client(Remote):
        pass
"#,
    ),
    (
        "pkg/patch.py",
        r#"from pkg.app import Local

Local.value = 1
Local.fetch = staticmethod(lambda: 1)
"#,
    ),
];

/// `super()` in `Wrapper` runs `Offline.fetch` on a `Store` the `win32` statement makes, which
/// puts `Offline` after `Wrapper`; the other statement's `Store` runs `Remote.fetch`.
const SUPER_ON_OTHER_STATEMENTS: &str = r#"import sys
import time


class Remote:
    def request(self):
        time.sleep(1)

    fetch = request


class Wrapper(Remote):
    async def run(self):
        return super().fetch()  # EFF101 [heuristic]

    async def ask(self):
        return super().request()  # EFF101


class Offline(Remote):
    def fetch(self):
        return 0


if sys.platform == "win32":

    class Store(Wrapper, Offline):
        pass

else:

    class Store(Wrapper):
        pass
"#;

/// A store through a receiver of no class of what a helper returns leaves a call or a property
/// read of the name no exact claim on its targets, a method read on its class by name, the class
/// read through `type()` and a member of a union too, while what the call returns stays what the
/// class's method returns: the write through it, or through what a mapping pattern reads by
/// `get`, is still one of `Model.items`.
const UNTYPED_STORES_KEEP_VALUES: &str = r#"import time

from pkg.model import Model


class Loader:
    def __init__(self, model: Model):
        self.model = model

    def load(self) -> Model:
        time.sleep(1)
        return self.model

    @classmethod
    def reset(cls):
        time.sleep(1)

    @property
    def size(self):
        time.sleep(1)
        return 1


class Store:
    def load(self):
        time.sleep(1)


class Records(dict):
    def get(self, key, default=None) -> Model:
        return self[key]


def make(options, name):
    return options.get(name)


def install(obj, options):
    obj.load = make(options, "load")
    obj.get = make(options, "get")
    cls = type(obj)
    cls.reset = make(options, "reset")
    cls.size = make(options, "size")


async def refresh(loader: Loader):
    model = loader.load()  # EFF101 [heuristic]
    model.items.append(1)  # MUT201
    reset = Loader.reset
    reset()  # EFF101 [heuristic]
    return loader.size  # EFF101 [heuristic]


async def either(source: Loader | Store):
    source.load()  # EFF101 [heuristic]


def update(records: Records):
    match records:
        case {"active": model}:
            model.items.append(1)  # MUT201
"#;

/// [`UNTYPED_STORES`]'s neighbours where the project derives enumerations from a builtin type:
/// an instance of `enum.Enum` has no `__call__`, so neither a value of the builtin type (which
/// may be one under R2) nor a member stored under a name leaves the method a candidate only.
const UNTYPED_STORES_ENUMS: &str = r#"import time
from enum import Enum


class Mode(str, Enum):
    FAST = "fast"


class Status(Enum):
    OK = 1


class Remote:
    def target(self):
        time.sleep(1)

    def status(self):
        time.sleep(1)


def install(obj, path: str):
    obj.target = path
    obj.status = Status.OK


async def stored_a_value_of_a_builtin_type_an_enumeration_derives_from(remote: Remote):
    remote.target()  # EFF101


async def stored_a_member_of_an_enumeration(remote: Remote):
    remote.status()  # EFF101
"#;

/// An instance of a library class looks a name up in its own `__dict__` first too: a value that
/// may be a callable stored under the name through a receiver of no class, or of the library
/// class, may run instead of the library's method. Another name leaves the library's method.
const UNTYPED_STORES_LIBRARY: &str = r#"import requests


def fake(url):
    return None


def install(obj, hook):
    obj.get = hook


async def through_a_receiver_of_no_class(url):
    session = requests.Session()
    install(session, fake)
    return session.get(url)  # EFF101 [heuristic]


async def through_a_receiver_of_the_library_class(url):
    session = requests.Session()
    session.head = lambda url: None
    return session.head(url)  # EFF101 [heuristic]


async def another_name(url):
    return requests.Session().post(url)  # EFF101
"#;

/// [`UNTYPED_STORES`]'s instance of a class without `__call__` where calling the class may give
/// another object: a project `__new__` along its MRO may return a callable, and a project
/// decorator (a factory's call too) may make the name of the class or of a base hold a class
/// binding `__call__`. A value annotated with a class may be an instance of a subclass such a
/// decorator replaces. Each may be a callable, read through a property too. A decorator
/// returning its parameter, a `__new__` only type checkers read, and a decorator factory only
/// type checkers read as a function (the module runs a class keeping the class) keep the value
/// no callable.
const UNTYPED_STORES_CONSTRUCTED: &str = r#"import time
from typing import TYPE_CHECKING, Callable, TypeVar

T = TypeVar("T")
REGISTRY = []


def callable_(cls):
    class Wrapped(cls):
        def __call__(self):
            pass

    return Wrapped


def use_backend(backend):
    def decorate(cls):
        return backend

    return decorate


def register(cls):
    REGISTRY.append(cls)
    return cls


if TYPE_CHECKING:

    def tag(name: str) -> Callable[[type[T]], type[T]]: ...

else:

    class tag:
        def __init__(self, name):
            self.name = name

        def __call__(self, cls):
            REGISTRY.append(cls)
            return cls


class Local:
    def __call__(self):
        pass


class Sender:
    def __new__(cls, dry_run):
        return print if dry_run else object.__new__(cls)


@use_backend(Local)
class Backend:
    pass


@callable_
class Hook:
    pass


class DerivedSender(Sender):
    pass


class DerivedHook(Hook):
    pass


class Plain:
    pass


@callable_
class Quiet(Plain):
    pass


@register
class Registered:
    pass


@tag("local")
class Tagged:
    pass


class Declared:
    if TYPE_CHECKING:

        def __new__(cls) -> "Declared": ...


class Settings:
    @property
    def sender(self):
        return Sender(dry_run=True)

    @property
    def backend(self):
        return Backend()


class Remote:
    def send(self):
        time.sleep(1)

    def send_read(self):
        time.sleep(1)

    def backend(self):
        time.sleep(1)

    def backend_read(self):
        time.sleep(1)

    def hook(self):
        time.sleep(1)

    def derived_sender(self):
        time.sleep(1)

    def derived_hook(self):
        time.sleep(1)

    def plain(self):
        time.sleep(1)

    def registered(self):
        time.sleep(1)

    def tagged(self):
        time.sleep(1)

    def declared(self):
        time.sleep(1)


def make_plain() -> Plain:
    return Quiet()


def install(obj, settings: Settings):
    obj.send = Sender(dry_run=True)
    obj.send_read = settings.sender
    obj.backend = Backend()
    obj.backend_read = settings.backend
    obj.hook = Hook()
    obj.derived_sender = DerivedSender(dry_run=True)
    obj.derived_hook = DerivedHook()
    obj.plain = make_plain()
    obj.registered = Registered()
    obj.tagged = Tagged()
    obj.declared = Declared()


async def a_new_returning_a_callable(remote: Remote):
    remote.send()  # EFF101 [heuristic]


async def a_new_returning_a_callable_read_through_a_property(remote: Remote):
    remote.send_read()  # EFF101 [heuristic]


async def a_factory_replacing_the_class(remote: Remote):
    remote.backend()  # EFF101 [heuristic]


async def a_factory_replacing_the_class_read_through_a_property(remote: Remote):
    remote.backend_read()  # EFF101 [heuristic]


async def a_decorator_returning_a_callable_subclass(remote: Remote):
    remote.hook()  # EFF101 [heuristic]


async def a_base_binding_new(remote: Remote):
    remote.derived_sender()  # EFF101 [heuristic]


async def a_base_a_decorator_replaces(remote: Remote):
    remote.derived_hook()  # EFF101 [heuristic]


async def a_subclass_a_decorator_replaces(remote: Remote):
    remote.plain()  # EFF101 [heuristic]


async def a_decorator_returning_its_parameter(remote: Remote):
    remote.registered()  # EFF101


async def a_decorator_factory_only_type_checkers_read(remote: Remote):
    remote.tagged()  # EFF101


async def a_new_only_type_checkers_read(remote: Remote):
    remote.declared()  # EFF101
"#;

#[test]
fn a_step_the_lookup_cannot_follow_leaves_the_call_no_exact_claim() {
    check_marks(
        "lookup_library_bases",
        &[("pkg/bases.py", LIBRARY_BASES)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores",
        &[("pkg/stores.py", UNTYPED_STORES)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_handed_any",
        &[("pkg/stores.py", UNTYPED_STORES_HANDED_ANY)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_handed_on",
        &[("pkg/stores.py", UNTYPED_STORES_HANDED_ON)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_escaped",
        &[("pkg/stores.py", UNTYPED_STORES_ESCAPED)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_other_calls",
        &[("pkg/stores.py", UNTYPED_STORES_OTHER_CALLS)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_hooks",
        &[
            ("pkg/hooks.py", UNTYPED_STORES_HOOKS),
            ("pkg/handed.py", UNTYPED_STORES_HANDED_MODULE),
            ("pkg/captured.py", UNTYPED_STORES_CAPTURED_MODULE),
            ("pkg/app.py", UNTYPED_STORES_HOOKED),
        ],
        &["EFF101"],
    );
    let heuristic = "EFF101 [heuristic]";
    // What the rows below import: nothing, a class, the names of a star import, or two modules
    // holding a class of the same name.
    let alone: &[(&str, &str)] = &[];
    let imported = &[(
        "pkg/models.py",
        "import requests\n\n\nclass Imported(requests.Session):\n    pass\n",
    )][..];
    let starred = &[(
        "pkg/settings.py",
        "import requests\n\n\nclass Backend(requests.Session):\n    pass\n",
    )][..];
    let both = &[
        imported[0],
        (
            "pkg/remote.py",
            "import requests\n\n\nclass Imported(requests.Session):\n    pass\n",
        ),
    ][..];
    // `both`, and a module storing into an import name of `pkg.app` ([`UNTYPED_STORES_PATCH_STORED`]).
    let patched = |patch: &'static str| vec![both[0], both[1], ("pkg/patch.py", patch)];
    let stored = patched(UNTYPED_STORES_PATCH_STORED);
    let stored_beside = patched(UNTYPED_STORES_PATCH_OTHER);
    let mut chosen = stored.clone();
    chosen.push(("pkg/choice.py", UNTYPED_STORES_CHOICE));
    let switched = "import pkg.models as backend\nfrom pkg import patch\n\npatch.switch()\n";
    let handed = format!("{switched}install(backend.Imported)");
    let aliased = format!(
        "{switched}Chosen = backend.Imported\n\n\ndef setup():\n    install(Chosen)\n\n\nsetup()"
    );
    let chosen_elsewhere = format!("{switched}from pkg.choice import Chosen\n\ninstall(Chosen)");
    let rebound = [
        (
            "switched",
            "def switch():\n    global Named\n    Named = Other\n\n\nswitch()\ninstall(Named)",
            heuristic,
            heuristic,
            alone,
        ),
        (
            "switched_on_some_paths",
            "def pick(flag):\n    global Named\n    if flag:\n        Named = Other\n\n\npick(True)\ninstall(Named)",
            heuristic,
            heuristic,
            alone,
        ),
        (
            "alias_switched",
            "Backend = Third\n\n\ndef configure():\n    global Backend\n    Backend = Other\n\n\nconfigure()\ninstall(Backend)",
            heuristic,
            heuristic,
            alone,
        ),
        (
            "alias_of_a_switched_alias",
            "Backend = Third\n\n\ndef configure():\n    global Backend\n    Backend = Other\n\n\nconfigure()\nActive = Backend\ninstall(Active)",
            heuristic,
            heuristic,
            alone,
        ),
        (
            "bound_again_by_the_module",
            "Backend = Third\ninstall(Backend)\nBackend = Other",
            "EFF101",
            heuristic,
            alone,
        ),
        (
            "bound_by_the_module",
            "Named = Other\ninstall(Named)",
            heuristic,
            "EFF101",
            alone,
        ),
        (
            "bound_once",
            "def local():\n    Named = Other\n    return Named\n\n\nlocal()\ninstall(Named)",
            "EFF101",
            "EFF101",
            alone,
        ),
        (
            "star_import_after_the_binding",
            "Backend = Third\nfrom pkg.settings import *\ninstall(Backend)",
            heuristic,
            heuristic,
            starred,
        ),
        (
            "star_import_before_the_binding",
            "from pkg.settings import *\nBackend = Third\ninstall(Backend)",
            "EFF101",
            heuristic,
            starred,
        ),
        (
            "imported",
            "from pkg.models import Imported as Backend\n\ninstall(Backend)",
            "EFF101",
            "EFF101",
            imported,
        ),
        (
            "import_switched",
            "from pkg.models import Imported as Backend\n\n\ndef configure():\n    global Backend\n    Backend = Other\n\n\nconfigure()\ninstall(Backend)",
            heuristic,
            heuristic,
            imported,
        ),
        (
            "import_switched_read_in_a_function",
            "from pkg.models import Imported as Backend\n\n\ndef configure():\n    global Backend\n    Backend = Other\n\n\ndef setup():\n    install(Backend)\n\n\nconfigure()\nsetup()",
            heuristic,
            heuristic,
            imported,
        ),
        (
            "module_attribute",
            "import pkg.models as backend\n\ninstall(backend.Imported)",
            "EFF101",
            "EFF101",
            imported,
        ),
        (
            "module_switched",
            "import pkg.models as backend\n\n\ndef configure():\n    global backend\n    import pkg.remote as backend\n\n\nconfigure()\ninstall(backend.Imported)",
            heuristic,
            heuristic,
            both,
        ),
        (
            "module_stored_elsewhere",
            handed.as_str(),
            heuristic,
            heuristic,
            &stored[..],
        ),
        (
            "module_alias_stored_elsewhere",
            aliased.as_str(),
            heuristic,
            heuristic,
            &stored[..],
        ),
        (
            "module_read_elsewhere_stored",
            chosen_elsewhere.as_str(),
            heuristic,
            heuristic,
            &chosen[..],
        ),
        (
            "module_other_name_stored",
            handed.as_str(),
            "EFF101",
            "EFF101",
            &stored_beside[..],
        ),
    ];
    for (name, rebinding, other, third, modules) in rebound {
        let text = (UNTYPED_STORES_REBOUND.replace("{rebinding}", rebinding))
            .replace("{other}", other)
            .replace("{third}", third);
        let mut files = modules.to_vec();
        files.push(("pkg/app.py", text.as_str()));
        check_marks(
            &format!("lookup_untyped_stores_rebound_{name}"),
            &files,
            &["EFF101"],
        );
    }
    check_marks(
        "lookup_untyped_stores_rebound_elsewhere",
        &[
            ("pkg/models.py", UNTYPED_STORES_REBOUND_MODELS),
            ("pkg/app.py", UNTYPED_STORES_REBOUND_APP),
        ],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_keep_values",
        &[
            ("pkg/model.py", MODEL),
            ("pkg/stores.py", UNTYPED_STORES_KEEP_VALUES),
        ],
        &["EFF101", "MUT201"],
    );
    check_marks(
        "lookup_untyped_stores_enums",
        &[("pkg/stores.py", UNTYPED_STORES_ENUMS)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_library",
        &[("pkg/app.py", UNTYPED_STORES_LIBRARY)],
        &["EFF101"],
    );
    check_marks(
        "lookup_untyped_stores_constructed",
        &[("pkg/stores.py", UNTYPED_STORES_CONSTRUCTED)],
        &["EFF101"],
    );
    check_marks(
        "lookup_metaclasses",
        &[("pkg/meta.py", METACLASSES)],
        &["EFF101"],
    );
    check_marks(
        "lookup_new_methods",
        &[("pkg/new.py", NEW_METHODS)],
        &["EFF101"],
    );
    check_marks(
        "lookup_class_decorators",
        &[
            ("pkg/decorators.py", CLASS_DECORATORS),
            ("pkg/app.py", DECORATED_CLASSES),
        ],
        &["EFF101"],
    );
    check_marks(
        "lookup_rebound_past_body",
        &[("pkg/app.py", REBOUND_PAST_BODY)],
        &["EFF101"],
    );
    check_marks("lookup_rebound_elsewhere", REBOUND_ELSEWHERE, &["EFF101"]);
    check_marks(
        "lookup_super_other_statements",
        &[("pkg/store.py", SUPER_ON_OTHER_STATEMENTS)],
        &["EFF101"],
    );
}

/// A named class constructs itself and finds its own methods; `cls` in a class method may be
/// any subclass.
const NAMED: &str = r#"import time


class Base:
    def read(self):
        return 1

    @classmethod
    def make(cls):
        return cls()


class Slow(Base):
    def __init__(self):
        time.sleep(1)

    def read(self):
        time.sleep(1)


async def construct_base():
    Base()


async def construct_slow():
    Slow()  # EFF101


async def through_base(obj):
    Base.read(obj)


async def through_slow(obj):
    Slow.read(obj)  # EFF101


async def through_cls():
    Base.make()  # EFF101 [heuristic]
"#;

#[test]
fn a_named_class_constructs_itself_and_finds_its_own_methods() {
    check_marks("named_class", &[("pkg/named.py", NAMED)], &["EFF101"]);
}

/// A class method called through its class binds the class to `cls`: the first argument is
/// its second parameter. A static method and a plain function called through the class bind
/// none.
const CLASS_CALLS: &str = r#"from pkg.model import Model


class Store:
    @classmethod
    def drain(cls, xs):
        xs.clear()

    @classmethod
    def drain_through(cls, xs):
        cls.drain(xs)

    @classmethod
    def keep(cls, xs, ys):
        ys.clear()

    @staticmethod
    def wipe(xs):
        xs.clear()

    def own(self, xs):
        xs.clear()


def through_class(m: Model, other: list):
    Store.drain(m.items)  # MUT201
    Store.drain_through(m.items)  # MUT201
    Store.keep(m.items, other)
    Store.wipe(m.items)  # MUT201
    Store.own(Store(), m.items)  # MUT201
    Store.own(m.items, other)
"#;

const MODEL: &str = r#"class Model:
    def __init__(self):
        self.items = []
"#;

#[test]
fn class_methods_called_through_their_class_bind_the_class() {
    check_marks(
        "class_calls",
        &[("pkg/model.py", MODEL), ("pkg/store.py", CLASS_CALLS)],
        &["MUT201"],
    );
}

/// Calling an instance runs its `__call__` with the instance as `self`, and returns what that
/// returns; constructing a class returns the new instance.
const CALLABLE: &str = r#"import functools


@functools.cache
def shared():
    return [1]


class Provider:
    def __call__(self):
        return shared()


class Holder(Provider):
    def __init__(self):
        self.items = []


def via(p: Provider):
    return p()


def use(p: Provider):
    via(Provider()).clear()  # MUT114
    p().clear()  # MUT114
    Holder().items.clear()
"#;

#[test]
fn calling_an_instance_runs_its_call_method_on_it() {
    check_marks("callable", &[("pkg/callable.py", CALLABLE)], &["MUT114"]);
}

/// Constructing a frozen dataclass through its module makes a new object, as importing it does.
const RECORDS: &str = r#"from dataclasses import dataclass


@dataclass(frozen=True)
class Record:
    items: list
"#;

const USES: &str = r#"from pkg import records
from pkg.records import Record


def through_module():
    r = records.Record([])
    r.items.append(1)
    return r


def imported():
    r = Record([])
    r.items.append(1)
    return r


def given(r: records.Record):
    r.items.append(1)  # MUT108
"#;

#[test]
fn constructing_through_a_module_makes_a_new_object() {
    check_marks(
        "qualified_construction",
        &[("pkg/records.py", RECORDS), ("pkg/uses.py", USES)],
        &["MUT108"],
    );
}

/// The target of `with m as r` is what `m.__enter__()` returns (`await m.__aenter__()` for
/// `async with`): the declared return type, else the manager itself.
const MANAGERS: &str = r#"import time


class Resource:
    def read(self):
        time.sleep(1)


class Manager:
    def __enter__(self) -> Resource:
        return Resource()

    def __exit__(self, *exc):
        return None

    def read(self):
        return None


class AsyncManager:
    async def __aenter__(self) -> Resource:
        return Resource()

    async def __aexit__(self, *exc):
        return None

    def read(self):
        return None


class Itself:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return None

    def read(self):
        time.sleep(1)


async def entered():
    with Manager() as r:
        r.read()  # EFF101


async def entered_async():
    async with AsyncManager() as r:
        r.read()  # EFF101


async def manager_itself(m: Manager):
    m.read()
    with Itself() as i:
        i.read()  # EFF101
"#;

#[test]
fn a_with_target_is_what_the_manager_enters() {
    check_marks(
        "with_targets",
        &[("pkg/managers.py", MANAGERS)],
        &["EFF101"],
    );
}

/// A module-level name is what its module binds last: a definition after an import of the same
/// name shadows it (also for the modules importing the name), and an import after a definition
/// shadows the definition. A name an import binds and an `ImportError` fallback binds again is
/// either: a call of it runs one of the two, a waiting call for sure only when both are.
const SHADOWS: &str = r#"import time
import urllib.request
from time import sleep

import requests
from pkg.slow import helper


def sleep(delay):
    pass


def helper():
    return None


def fetch(url):
    return None


from requests import get as fetch


class Session:
    def __init__(self):
        time.sleep(1)


from requests import Session

try:
    from requests import post
except ImportError:
    def post(url):
        return urllib.request.urlopen(urllib.request.Request(url, method="POST"))

try:
    from requests import put
except ImportError:
    def put(url):
        return None


async def local(url):
    sleep(1)
    helper()
    fetch(url)  # EFF101
"#;

const SLOW: &str = r#"import time


def helper():
    time.sleep(1)
"#;

const SHADOW_USERS: &str = r#"from pkg.shadows import Session, fetch, helper, post, put, sleep


async def handler(url):
    sleep(1)
    helper()
    fetch(url)  # EFF101
    post(url)  # EFF101
    put(url)  # EFF101 [heuristic]
    Session()
"#;

#[test]
fn a_module_name_is_what_its_module_binds_last() {
    check_marks(
        "shadowed_imports",
        &[
            ("pkg/shadows.py", SHADOWS),
            ("pkg/slow.py", SLOW),
            ("pkg/users.py", SHADOW_USERS),
        ],
        &["EFF101"],
    );
}

/// A name bound to a different object on each path (an import and its `ImportError` fallback)
/// calls one of them: a library function or a member of a library module either way, a project
/// function of another module or a library one, a project function or a name heki does not
/// resolve. The call has a fact when every object has it, also through a helper. A parameter of
/// the name is none of them. A session made from either module, or by a class imported with a
/// fallback, is an instance of one of the two session classes, also as a `with` statement enters
/// it, and so is a parameter declared as a union: a call of its method runs one of each class's.
/// One of them a library class whose catalog tells states apart (`httpx.Client`, by its
/// transport), or a project class deriving from it, also overriding the method to call the
/// library's, leaves the call open, as the state is not the union's. A `functools.partial`
/// object of the name calls one of its objects.
const COMPAT: &str = r#"from functools import partial

import httpx
import requests

try:
    from httpx import get
except ImportError:
    from requests import get

try:
    from curl_cffi import requests as _http
except ImportError:
    import requests as _http

try:
    from pkg.waits import fetch
except ImportError:
    from fetchlib import fetch

try:
    from pkg.waits import download
except ImportError:
    from requests import get as download

try:
    from curl_cffi.requests import Session as Client
except ImportError:
    from requests import Session as Client


def sync_get(url):
    get(url)


async def direct(url):
    get(url)  # EFF101


async def through_helper(url):
    sync_get(url)  # EFF101


async def member(url):
    _http.get(url)  # EFF101


async def unresolved(url):
    fetch(url)  # EFF101 [heuristic]


async def other_module(url):
    download(url)  # EFF101


async def shadowed(get, url):
    get(url)


def each(urls):
    for url in urls:
        _http.get(url)  # EFF102


async def aliased(url):
    post = _http.post
    post(url)  # EFF101


async def session(url):
    s = _http.Session()
    s.get(url)  # EFF101


def managed(url):
    with _http.Session() as s:
        return s.get(url)


async def through_managed(url):
    managed(url)  # EFF101


class Quiet:
    def get(self, url):
        return url


async def either(client: Quiet | requests.Session, url):
    client.get(url)  # EFF101 [heuristic]


async def constructed(url):
    with Client() as client:
        client.get(url)  # EFF101


async def held(url):
    get_slowly = partial(get, timeout=30)
    get_slowly(url)  # EFF101


async def stateful(client: httpx.Client | requests.Session, url):
    client.get(url)  # EFF101 [heuristic]


class Offline(httpx.Client):
    pass


async def inherited(client: Offline | requests.Session, url):
    client.get(url)  # EFF101 [heuristic]


class Retrying(httpx.Client):
    def get(self, url, **kwargs):
        return super().get(url, **kwargs)


async def overridden(client: Retrying | requests.Session, url):
    client.get(url)  # EFF101 [heuristic]
"#;

/// A name bound to a library function or a project function by an `if`: a query the project
/// function may skip by raising, which the loop catches, is no query on every iteration.
const QUERIES: &str = r#"from pandas import read_sql


def checked_query(sql, conn):
    if not sql.strip():
        raise ValueError("empty query")
    return read_sql(sql, conn)


def load(queries, conn, validate):
    query = checked_query if validate else read_sql
    for sql in queries:
        try:
            query(sql, conn)  # EFF103 [heuristic]
        except ValueError:
            continue
"#;

const WAITS: &str = r#"import time
import urllib.request


def fetch(url):
    time.sleep(1)


def download(url):
    return urllib.request.urlopen(urllib.request.Request(url))
"#;

#[test]
fn a_call_of_a_name_bound_on_several_paths_calls_one_of_its_objects() {
    check_marks(
        "fallback_imports",
        &[
            ("pkg/compat.py", COMPAT),
            ("pkg/waits.py", WAITS),
            ("pkg/queries.py", QUERIES),
        ],
        &["EFF101", "EFF102", "EFF103"],
    );
}

/// The sync and the async API of a library over shared code: unions of a class of each, generic
/// (`AnyCollection[T]`, whose call runs one class's method or the other's) and plain.
const UNION_TYPINGS: &str = r#"from typing import TYPE_CHECKING, Any, TypeVar, Union

if TYPE_CHECKING:
    from pkg.aio import AsyncClient, AsyncCollection
    from pkg.sync import Client, Collection

T = TypeVar("T")
AnyClient = Union["AsyncClient[Any]", "Client[Any]"]
AnyCollection = Union["AsyncCollection[T]", "Collection[T]"]
PlainCollection = Union["AsyncCollection[Any]", "Collection[Any]"]
"#;

const UNION_SYNC: &str = r#"import time
from typing import Generic

from pkg.typings import T


class Base(Generic[T]):
    def close(self) -> None:
        time.sleep(1)


class Client(Generic[T]):
    pass


class Collection(Base[T]):
    def with_options(self) -> "Collection[T]":
        time.sleep(1)
        return self


class Slow(Collection[T]):
    pass


class Logged(Collection[T]):
    def with_options(self) -> "Logged[T]":
        return self
"#;

const UNION_SHARED: &str = r#"from __future__ import annotations

from typing import TYPE_CHECKING, Generic

from pkg.typings import T

if TYPE_CHECKING:
    from pkg.typings import AnyClient, AnyCollection, PlainCollection


class _Stream(Generic[T]):
    def __init__(self, target: AnyClient | AnyCollection[T]) -> None:
        self._target = target.with_options()


def _prepare(target: PlainCollection) -> None:
    target.with_options()


def _prepare_any(target: AnyClient | PlainCollection) -> None:
    target.with_options()


def _close(target: PlainCollection) -> None:
    target.close()
"#;

/// A call on a parameter typed with a union runs the method of one class of it only when the
/// argument is an instance of that class: the async API passing its own `self`, or an argument it
/// annotates or constructs, runs no method of the sync class. An argument of the sync class or a
/// subclass, of the union, or of a class heki does not know runs it, and so does a call whose
/// callers heki does not see. A method both classes inherit runs on either.
const UNION_AIO: &str = r#"from typing import Any, Generic

from pkg.shared import _close, _prepare, _prepare_any, _Stream
from pkg.sync import Base, Collection, Slow
from pkg.typings import T, PlainCollection


class AsyncClient(Generic[T]):
    pass


class AsyncCollection(Base[T]):
    def with_options(self) -> "AsyncCollection[T]":
        return self

    async def watch(self) -> _Stream[T]:
        return _Stream(self)

    async def prepare(self) -> None:
        _prepare(self)

    async def close_all(self) -> None:
        _close(self)  # EFF101

    async def prepare_any(self) -> None:
        _prepare_any(self)


class Fast(AsyncCollection[T]):
    async def prepare_fast(self) -> None:
        _prepare(self)


async def constructed() -> _Stream[Any]:
    return _Stream(AsyncCollection())


async def annotated(c: AsyncCollection[Any]) -> None:
    _prepare(c)


async def sync_annotated(c: Collection[Any]) -> None:
    _prepare(c)  # EFF101 [heuristic]


async def sync_watch(c: Collection[Any]) -> _Stream[Any]:
    return _Stream(c)  # EFF101 [heuristic]


async def sync_subclass(c: Slow[Any]) -> None:
    _prepare(c)  # EFF101 [heuristic]


async def sync_constructed() -> None:
    _prepare(Collection())  # EFF101 [heuristic]


async def either(c: PlainCollection) -> None:
    _prepare(c)  # EFF101 [heuristic]


async def unknown(c) -> None:
    _prepare(c)  # EFF101 [heuristic]


async def direct(c: PlainCollection) -> None:
    c.with_options()  # EFF101 [heuristic]
"#;

#[test]
fn a_union_parameter_runs_the_method_of_the_class_its_callers_pass() {
    check_marks(
        "union_parameter_callers",
        &[
            ("pkg/typings.py", UNION_TYPINGS),
            ("pkg/sync.py", UNION_SYNC),
            ("pkg/shared.py", UNION_SHARED),
            ("pkg/aio.py", UNION_AIO),
        ],
        &["EFF101"],
    );
}

/// A method two classes of a union share, one binding the other's function in its body or after
/// it, or a subclass binding the function another class binds, runs on an instance of either, so
/// an argument of either class runs it, and so does any method where a class of the union holds
/// a callable in an instance attribute. A method of the value an attribute holds (`self.cb(1)`,
/// the `__call__` of an implementation of a protocol) runs on that value, whatever the
/// receiver's class. A class taking the method from a builtin base (`dict.clear`) runs no
/// project method itself: another class's method runs only on an instance of that class, and
/// an override in a subclass of it only on an instance of the subclass.
const SHARED_METHODS: &str = r#"import time
from typing import Callable, Protocol


class Disk:
    def flush(self):
        time.sleep(1)


class Cached:
    flush = Disk.flush


class Later:
    pass


Later.flush = Disk.flush


def save(dest: Disk | Cached):
    dest.flush()


def save_later(dest: Disk | Later):
    dest.flush()


async def cached():
    save(Cached())  # EFF101


async def later():
    save_later(Later())  # EFF101 [heuristic]


class Handler(Protocol):
    def __call__(self, x: int) -> None: ...


class Blocking:
    def __call__(self, x: int) -> None:
        time.sleep(1)


class Runner:
    def __init__(self, cb: Handler) -> None:
        self.cb = cb

    def run(self) -> None:
        self.cb(1)

    async def go(self) -> None:
        self.run()  # EFF101 [heuristic]


class Memory:
    def flush(self):
        pass


class Persistent(Memory):
    def flush(self):
        time.sleep(1)


class Adapter:
    def __init__(self, flush: Callable[[], None]):
        self.flush = flush


def keep(cache: Memory | Adapter):
    cache.flush()


async def persistent():
    keep(Persistent())  # EFF101 [heuristic]


def sync(self):
    time.sleep(1)


class Synced:
    flush = sync


class SyncedMemory(Memory):
    flush = sync


def store(cache: Memory | Synced):
    cache.flush()


async def synced_memory():
    store(SyncedMemory())  # EFF101 [heuristic]


class DiskCache:
    def clear(self):
        time.sleep(1)


class LocalCache(dict):
    pass


class SyncedCache(LocalCache):
    def clear(self):
        time.sleep(1)
        super().clear()


def reset(cache: DiskCache | LocalCache):
    cache.clear()


async def reset_disk():
    reset(DiskCache())  # EFF101 [heuristic]


async def reset_local():
    reset(LocalCache())


async def reset_synced():
    reset(SyncedCache())  # EFF101 [heuristic]
"#;

#[test]
fn a_method_two_classes_of_a_union_share_runs_on_either() {
    check_marks(
        "union_shared_methods",
        &[("pkg/shared.py", SHARED_METHODS)],
        &["EFF101"],
    );
}

/// An instance of one class of a union may run a method heki lists for no class of it alone: a
/// subclass of both taking it from its other base, a function bound to the name after the class
/// body or on the instance, a subclass binding it to a class that lacks it, or a class binding
/// another subclass's method. A method only such an instance runs runs on any class of the
/// union. A class sharing none of them keeps its callers apart: an argument of a class no
/// instance of which runs the method runs none of it.
const MEMBER_TAKES_ELSEWHERE: &str = r#"import time


def sync(self):
    time.sleep(1)


class Disk:
    def flush(self):
        time.sleep(1)


class Memory:
    def flush(self):
        pass

    async def handle(self):
        save(self)  # EFF101 [heuristic]


class Cached(Disk, Memory):
    pass


def save(dest: Disk | Memory):
    dest.flush()


class Ram:
    def flush(self):
        pass

    async def handle(self):
        save_ram(self)


def save_ram(dest: Disk | Ram):
    dest.flush()


class Service:
    def __init__(self, cache: Memory):
        self.cache = cache

    async def handle(self):
        save(self.cache)  # EFF101 [heuristic]


class Buffer:
    def flush(self):
        pass


Buffer.flush = sync


def drain(obj: Disk | Buffer):
    obj.flush()


async def patched():
    drain(Buffer())  # EFF101 [heuristic]


class Sink:
    def flush(self):
        pass


class DiskSink(Sink):
    def flush(self):
        time.sleep(1)


class SyncedSink(Sink):
    flush = sync


class Adapter:
    def flush(self):
        pass

    def __init__(self, backend: DiskSink):
        self.flush = backend.flush


def commit(obj: Sink | Adapter):
    obj.flush()


async def delegated():
    commit(Adapter(DiskSink()))  # EFF101 [heuristic]


class Stream:
    pass


class FileStream(Stream):
    flush = sync


def finish(obj: Sink | Stream):
    if hasattr(obj, "flush"):
        obj.flush()


async def optional():
    finish(FileStream())  # EFF101 [heuristic]


class Store:
    def flush(self):
        pass


class Local(Store):
    def flush(self):
        time.sleep(1)


class Backup(Store):
    flush = Local.flush


def persist(obj: Store | Ram):
    obj.flush()


async def shared():
    persist(Backup())  # EFF101 [heuristic]


async def unrelated():
    persist(Ram())
"#;

#[test]
fn a_union_member_may_run_a_method_another_class_brings_in() {
    check_marks(
        "union_member_takes_elsewhere",
        &[("pkg/members.py", MEMBER_TAKES_ELSEWHERE)],
        &["EFF101"],
    );
}

/// An `isinstance` test passes a value of a class its annotation names that neither derives
/// from the tested class nor is derived from it: a class registered with an ABC, or a subclass
/// of both. Where the test narrows the parameter, the class it leaves decides which class of a
/// union the value may be, also for a helper's callers, and for `self`. A test of a class of
/// the union the value may not be, and the branch where the test fails, keep it apart. A test
/// of a subclass of the annotated class keeps the annotation: another subclass of the union may
/// derive from it too.
const NARROWED_ARGUMENTS: &str = r#"import time
from abc import ABC


class Store(ABC):
    pass


class Disk:
    def flush(self):
        time.sleep(1)


Store.register(Disk)


class Memory(Store):
    def flush(self):
        pass


def save(dest: Disk | Memory):
    dest.flush()


async def registered(cache: Store):
    if isinstance(cache, Disk):
        save(cache)  # EFF101 [heuristic]


async def unannotated(cache):
    if isinstance(cache, Disk):
        save(cache)  # EFF101 [heuristic]


async def either(cache: Store):
    if isinstance(cache, (Disk, Memory)):
        save(cache)  # EFF101 [heuristic]


async def matched(cache: Store):
    match cache:
        case Disk():
            save(cache)  # EFF101 [heuristic]


async def returned(cache: Store):
    if not isinstance(cache, Disk):
        return
    save(cache)  # EFF101 [heuristic]


def route(cache: Store):
    if isinstance(cache, Disk):
        save(cache)


async def routed(cache: Store):
    route(cache)  # EFF101 [heuristic]


async def routed_disk():
    route(Disk())  # EFF101 [heuristic]


async def routed_memory():
    route(Memory())


async def in_memory(cache: Store):
    if isinstance(cache, Memory):
        save(cache)


async def otherwise(cache: Store):
    if isinstance(cache, Disk):
        return
    save(cache)


class Sink(ABC):
    pass


@Sink.register
class Pipe:
    def flush(self):
        time.sleep(1)


class Null(Sink):
    def flush(self):
        pass


def drain(out: Pipe | Null):
    out.flush()


async def decorated(sink: Sink):
    if isinstance(sink, Pipe):
        drain(sink)  # EFF101 [heuristic]


class Buffer:
    async def handle(self):
        if isinstance(self, File):
            write(self)  # EFF101 [heuristic]


class File:
    def flush(self):
        time.sleep(1)


class FileBuffer(Buffer, File):
    pass


class Ram(Buffer):
    def flush(self):
        pass


def write(out: File | Ram):
    out.flush()


async def mixed(buffer: Buffer):
    if isinstance(buffer, File):
        write(buffer)  # EFF101 [heuristic]


async def in_ram(buffer: Buffer):
    if isinstance(buffer, Ram):
        write(buffer)


class Cache:
    def flush(self):
        pass


class Remote(Cache):
    def flush(self):
        time.sleep(1)


class Writable(Cache):
    pass


class RemoteWriter(Remote, Writable):
    pass


def persist(target: Cache | Null):
    target.flush()


async def writable(cache: Cache):
    if isinstance(cache, Writable):
        persist(cache)  # EFF101 [heuristic]
"#;

#[test]
fn a_parameter_an_instance_test_narrows_may_be_a_class_its_annotation_does_not_name() {
    check_marks(
        "union_narrowed_arguments",
        &[("pkg/narrowed.py", NARROWED_ARGUMENTS)],
        &["EFF101"],
    );
}

/// A class of a union whose listed targets leave out what a subclass runs (an override of a
/// method it takes from a library) is judged class by class, up to the dispatch limit: past it
/// another class's method runs on it too.
#[test]
fn a_union_member_with_more_subclasses_than_the_limit_may_run_any_method() {
    let mut source = String::from(
        r#"import time


class DiskCache:
    def clear(self):
        time.sleep(1)


class Many(dict):
    pass


class SyncedMany(Many):
    def clear(self):
        time.sleep(1)
        super().clear()


def reset(cache: DiskCache | Many):
    cache.clear()


async def reset_many():
    reset(Many())  # EFF101 [heuristic]
"#,
    );
    for i in 0..64 {
        source.push_str(&format!("\n\nclass Many{i}(Many):\n    pass\n"));
    }
    check_marks(
        "union_member_past_the_limit",
        &[("pkg/many.py", &source)],
        &["EFF101"],
    );
}

/// An awaited call on a value of one of several classes runs none of their plain methods whose
/// result cannot be awaited, as an awaited call of one class's method drops such overrides: the
/// `await` raises on it. So does an awaited call of one of several named functions. Not
/// awaited, or where every one of them is such a method, the call runs each. A result of a class
/// a project decorator replaces (with a subclass binding `__await__`) may be awaited.
const AWAITED_ONE_OF: &str = r#"import asyncio
import time
from contextlib import asynccontextmanager
from typing import Any, AsyncGenerator, Optional, Union


class Created:
    pass


class ArtifactClient:
    def create_artifact(self) -> Created:
        time.sleep(1)
        return Created()


class ArtifactAsyncClient:
    async def create_artifact(self) -> Created:
        return Created()


class AsyncClient(ArtifactAsyncClient):
    async def __aenter__(self) -> "AsyncClient":
        return self

    async def __aexit__(self, *exc_info: Any) -> Optional[bool]:
        return None


class SyncClient(ArtifactClient):
    def __enter__(self) -> "SyncClient":
        return self

    def __exit__(self, *exc_info: Any) -> None:
        pass


def get_client(sync_client: bool = False) -> Union["SyncClient", "AsyncClient"]:
    if sync_client:
        return SyncClient()
    return AsyncClient()


@asynccontextmanager
async def asyncnullcontext(value: Any = None) -> AsyncGenerator[Any, None]:
    yield value


async def acreate(client: "AsyncClient | None" = None) -> Created:
    local_client_context = asyncnullcontext(client) if client else get_client()
    async with local_client_context as c:
        return await c.create_artifact()


async def awaited(sync_client: bool) -> Created:
    c = SyncClient() if sync_client else AsyncClient()
    return await c.create_artifact()


async def unawaited(sync_client: bool) -> None:
    c = SyncClient() if sync_client else AsyncClient()
    c.create_artifact()  # EFF101 [heuristic]


class BlockingClient:
    def create_artifact(self) -> Created:
        time.sleep(1)
        return Created()


async def every_one_sync(blocking: bool) -> Created:
    c = BlockingClient() if blocking else SyncClient()
    return await c.create_artifact()  # EFF101


def offline_connect(host: str, port: int) -> tuple:
    time.sleep(1)
    return (None, None)


async def connect(offline: bool) -> None:
    open_connection = offline_connect if offline else asyncio.open_connection
    await open_connection("localhost", 8080)


async def connect_unawaited(offline: bool) -> None:
    open_connection = offline_connect if offline else asyncio.open_connection
    open_connection("localhost", 8080)  # EFF101 [heuristic]


def awaitable(cls):
    class Awaitable(cls):
        def __await__(self):
            return self.wait().__await__()

    return Awaitable


@awaitable
class Connection:
    async def wait(self):
        return self


def legacy_connect(host: str, port: int) -> Connection:
    time.sleep(1)
    return Connection()


async def connect_legacy(legacy: bool) -> None:
    open_connection = legacy_connect if legacy else asyncio.open_connection
    await open_connection("localhost", 8080)  # EFF101 [heuristic]
"#;

#[test]
fn an_awaited_call_on_one_of_several_classes_runs_no_method_it_cannot_await() {
    check_marks(
        "awaited_one_of",
        &[("pkg/clients.py", AWAITED_ONE_OF)],
        &["EFF101"],
    );
}

/// A value bound on several paths to constructions of a class by name is an instance of exactly
/// that class, also as a member of a union: a method it runs calls no subclass's override of
/// another method. A binding of a value that may be a subclass's instance keeps them.
const BOUND_ON_PATHS: &str = r#"import io
from io import StringIO


class TruncatingStringIO(io.StringIO):
    def getvalue(self) -> str:
        return super().getvalue() + self._notice()

    def _notice(self) -> str:
        return ""


class FileBackedStringIO(TruncatingStringIO):
    def __init__(self, file: io.BufferedWriter) -> None:
        super().__init__()
        self._file = file

    def _notice(self) -> str:
        self._file.flush()
        return " (full output in a file)"


def make_buffer() -> TruncatingStringIO:
    return TruncatingStringIO()


def render(text: str, limit: int | None) -> str:
    if limit is None:
        stream = io.StringIO()
    else:
        stream = TruncatingStringIO()
    stream.write(text)
    return stream.getvalue()


def render_imported(text: str, limit: int | None) -> str:
    stream = StringIO() if limit is None else TruncatingStringIO()
    stream.write(text)
    return stream.getvalue()


def render_same(text: str, initial: str | None) -> str:
    if initial is None:
        stream = TruncatingStringIO()
    else:
        stream = TruncatingStringIO(initial)
    stream.write(text)
    return stream.getvalue()


def render_made(text: str, limit: int | None) -> str:
    if limit is None:
        stream = io.StringIO()
    else:
        stream = make_buffer()
    stream.write(text)
    return stream.getvalue()


def render_backed(text: str, file: io.BufferedWriter | None) -> str:
    if file is None:
        stream = io.StringIO()
    else:
        stream = FileBackedStringIO(file)
    stream.write(text)
    return stream.getvalue()


async def handle(text: str) -> str:
    return render(text, 100)


async def handle_imported(text: str) -> str:
    return render_imported(text, 100)


async def handle_same(text: str) -> str:
    return render_same(text, "> ")


async def handle_made(text: str) -> str:
    return render_made(text, 100)  # EFF105


async def handle_backed(text: str, file: io.BufferedWriter) -> str:
    return render_backed(text, file)  # EFF105
"#;

#[test]
fn a_value_bound_on_several_paths_keeps_the_exact_class_of_each_construction() {
    check_marks_in(
        "bound_on_paths",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n",
        &[("pkg/render.py", BOUND_ON_PATHS)],
        &["EFF105"],
    );
}

/// A module `parse.py` in every package below, with a function of its own name.
const PARSE_MODULE: &str = r#"import time


def parse(x):
    time.sleep(1)
    return x


def helper():
    time.sleep(1)
"#;

/// `from pkg.rebind_rel import parse` takes the attribute `parse` of the package once its
/// `__init__.py` has run, and the submodule only when the package binds no such name. A package
/// binding it through the submodule binds it after the submodule was loaded, for good: the
/// function. A package binding it otherwise holds it only until something first imports the
/// submodule, which then replaces it: either object, so no report. A `from` import of the
/// submodule itself (`from pkg.rebind_abs.parse import helper`) takes the module.
const PACKAGE_NAME_USERS: &str = r#"import pkg.rebind_abs
import pkg.rebind_rel.parse as imported_as
from pkg.elsewhere import parse as elsewhere_parse
from pkg.facade import parse as facade_parse
from pkg.own_def import parse as own_parse
from pkg.plain import parse as plain_parse
from pkg.rebind_abs import parse as abs_parse
from pkg.rebind_abs.parse import helper
from pkg.rebind_alias import parse as alias_parse
from pkg.rebind_rel import parse as rel_parse
from pkg.self_import import parse as self_parse


async def absolute_reexport(x):
    return abs_parse(x)  # EFF101


async def relative_reexport(x):
    return rel_parse(x)  # EFF101


async def rebound_by_alias(x):
    return alias_parse(x)  # EFF101


async def package_attribute(x):
    return pkg.rebind_abs.parse(x)  # EFF101


async def import_as(x):
    return imported_as(x)  # EFF101


async def through_a_facade(x):
    return facade_parse(x)  # EFF101


async def from_the_submodule():
    helper()  # EFF101


async def submodule_of_an_empty_init(x):
    plain_parse.helper()  # EFF101
    return plain_parse(x)


async def submodule_the_init_imports(x):
    self_parse.helper()  # EFF101
    return self_parse(x)


async def bound_before_any_load(x):
    return own_parse(x)


async def bound_from_another_module(x):
    return elsewhere_parse(x)
"#;

const REBIND_ALIAS_INIT: &str = r#"from . import parse

parse = parse.parse


async def inside(x):
    return parse(x)  # EFF101
"#;

const OWN_DEF_INIT: &str = r#"import time


def parse(x):
    time.sleep(1)
    return x
"#;

#[test]
fn a_package_name_over_a_submodule_is_what_the_package_binds_last() {
    check_marks(
        "package_names",
        &[
            (
                "pkg/rebind_abs/__init__.py",
                "from pkg.rebind_abs.parse import parse\n",
            ),
            ("pkg/rebind_abs/parse.py", PARSE_MODULE),
            ("pkg/rebind_rel/__init__.py", "from .parse import parse\n"),
            ("pkg/rebind_rel/parse.py", PARSE_MODULE),
            ("pkg/rebind_alias/__init__.py", REBIND_ALIAS_INIT),
            ("pkg/rebind_alias/parse.py", PARSE_MODULE),
            ("pkg/plain/__init__.py", ""),
            ("pkg/plain/parse.py", PARSE_MODULE),
            ("pkg/self_import/__init__.py", "from . import parse\n"),
            ("pkg/self_import/parse.py", PARSE_MODULE),
            ("pkg/own_def/__init__.py", OWN_DEF_INIT),
            ("pkg/own_def/parse.py", PARSE_MODULE),
            ("pkg/elsewhere/__init__.py", "from .core import parse\n"),
            ("pkg/elsewhere/core.py", PARSE_MODULE),
            ("pkg/elsewhere/parse.py", PARSE_MODULE),
            ("pkg/facade.py", "from pkg.rebind_rel import parse\n"),
            ("pkg/users.py", PACKAGE_NAME_USERS),
        ],
        &["EFF101"],
    );
}

/// `from pkg.unread import parse` where the package's `__init__.py` does not parse: what it
/// binds is not known, so the call is taken neither as the submodule's function nor as an
/// attribute of the package.
#[test]
fn a_package_name_over_a_submodule_is_open_when_the_init_is_unread() {
    let p = Project::new("package_name_unread_init");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/unread/__init__.py", "from .parse import parse\n");
    p.write("pkg/unread/parse.py", PARSE_MODULE);
    p.write(
        "pkg/users.py",
        "from pkg.unread import parse\n\n\nasync def go(x):\n    return parse(x)\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.contains("pkg/users.py:5:12: EFF101 "), "{stdout}");
    p.write("pkg/unread/__init__.py", "print \"done\"\n");
    let (code, stdout, _) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("pkg/unread/__init__.py:1:7: invalid-syntax [error] syntax error: "),
        "{stdout}"
    );
    assert!(!stdout.contains("EFF101"), "{stdout}");
}

#[test]
fn a_package_import_bound_again_is_open() {
    let p = Project::new("package_import_bound_again");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("pkg/__init__.py", "");
    p.write("pkg/rebound/parse.py", PARSE_MODULE);
    p.write(
        "pkg/users.py",
        "from pkg.rebound import parse\n\n\nasync def go(x):\n    return parse(x)\n",
    );
    for init in [
        "from .parse import parse\n\nif FAST:\n    parse = lambda x: x\n",
        "try:\n    from ._speedups import parse\nexcept ImportError:\n    from .parse import parse\n",
    ] {
        p.write("pkg/rebound/__init__.py", init);
        let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
        assert_eq!(code, 0, "{init}\n{stdout}{stderr}");
        assert!(!stdout.contains("EFF101"), "{init}\n{stdout}");
    }
}

/// A module of public functions that block, and a private one.
const STAR_IMPL: &str = r#"import time


def fetch(url):
    time.sleep(1)
    return url


def _hidden(url):
    time.sleep(1)
    return url
"#;

/// A module whose `__all__` lists one of its two blocking functions.
const LISTED_IMPL: &str = r#"import time

__all__ = ["fetch"]


def fetch(url):
    time.sleep(1)
    return url


def unlisted(url):
    time.sleep(1)
    return url
"#;

/// A package re-exporting with `from ._impl import *`, which reads the names it binds too.
const LISTED_INIT: &str = r#"from ._impl import *  # noqa: F403


async def inside(url):
    return fetch(url)  # EFF101
"#;

/// The names a star import binds read through the package: those of the module's `__all__`,
/// also a list of many names, without one its public names, also down a chain of star imports,
/// as the package's name over a submodule, and a submodule an `__all__` lists. A name the
/// module's `__all__` does not list, a private name, a name read through an `__all__` heki
/// cannot read (built by a comprehension, unpacking another list, grown by a function, also
/// through a module star-importing that package), one two star imports bind to different
/// objects, and one a star import of a module outside the project may bind are not the module's
/// function, nor is a star-imported name over a submodule it is not read through.
const STAR_USERS: &str = r#"from pkg import listed
from pkg import public
from pkg.chain import deep
from pkg.coreparse import core
from pkg.coreparse import parse as core_parse
from pkg.dynamic import fetch as dynamic_fetch
from pkg.extended import fetch as extended_fetch
from pkg.fallback import fetch as fallback_fetch
from pkg.grown import fetch as grown_fetch
from pkg.listed import fetch, unlisted
from pkg.long_listed import fetch as long_fetch
from pkg.parsepkg import parse
from pkg.public import fetch as public_fetch
from pkg.rewrap import fetch as rewrapped_fetch
from pkg.shadowed import fetch as shadowed_fetch
from pkg.tools import tool


async def through_the_package(url):
    return fetch(url)  # EFF101


async def attribute_of_the_package(url):
    return listed.fetch(url)  # EFF101


async def not_in_all(url):
    return unlisted(url)


async def public_name(url):
    return public_fetch(url)  # EFF101


async def private_name(url):
    return public._hidden(url)


async def down_a_chain(url):
    return deep(url)  # EFF101


async def through_an_unreadable_all(url):
    return dynamic_fetch(url)


async def through_a_package_with_an_unreadable_all(url):
    return rewrapped_fetch(url)


async def through_a_long_all(url):
    return long_fetch(url)  # EFF101


async def through_an_all_unpacking_another(url):
    return extended_fetch(url)


async def through_an_all_a_function_grows(url):
    return grown_fetch(url)


async def bound_by_two_star_imports(url):
    return fallback_fetch(url)


async def after_a_star_import_from_outside(url):
    return shadowed_fetch(url)


async def submodule_function(x):
    return parse(x)  # EFF101


async def over_a_submodule(x):
    return core_parse(x)


async def a_submodule_of_the_package(x):
    return core.parse(x)  # EFF101


async def a_submodule_all_lists(x):
    return tool.parse(x)  # EFF101
"#;

/// Constants a star import binds, read in the importing module: a sleep of no time and a
/// `data:` URL end at once, as the literals would. Two star imports binding a name to two
/// constants leave its value open.
const STAR_CONSTANTS: &str = r#"import time
from urllib.request import urlopen

from pkg.settings import *  # noqa: F403
from pkg.more_settings import *  # noqa: F403


async def no_pause():
    time.sleep(PAUSE)


async def a_wait():
    time.sleep(WAIT)  # EFF101


async def local_page():
    urlopen(PAGE).read()


async def remote_page():
    urlopen(REMOTE).read()  # EFF101


async def bound_twice():
    time.sleep(TWICE)  # EFF101
"#;

/// `LISTED_IMPL` with an `__all__` of many more names, which the module binds too.
fn long_listed_impl() -> String {
    let names: String = (0..40).map(|i| format!("    \"name{i}\",\n")).collect();
    let bound: String = (0..40).map(|i| format!("name{i} = {i}\n")).collect();
    LISTED_IMPL.replace(
        "__all__ = [\"fetch\"]\n",
        &format!("__all__ = [\n    \"fetch\",\n{names}]\n\n{bound}"),
    )
}

#[test]
fn a_star_import_binds_the_names_of_the_module_it_imports() {
    let dynamic_impl = format!(
        "{STAR_IMPL}\n\n__all__ = [name for name in dir() if not name.startswith(\"_\")]\n"
    );
    let long_impl = long_listed_impl();
    let extended_impl = format!(
        "from pkg.chain import second\n\n{}",
        LISTED_IMPL.replace("[\"fetch\"]", "[*second.__all__, \"fetch\"]")
    );
    let grown_impl = format!("{long_impl}\n\ndef register(name):\n    __all__.append(name)\n");
    check_marks(
        "star_imports",
        &[
            ("pkg/listed/__init__.py", LISTED_INIT),
            ("pkg/listed/_impl.py", LISTED_IMPL),
            ("pkg/public/__init__.py", "from ._impl import *\n"),
            ("pkg/public/_impl.py", STAR_IMPL),
            ("pkg/chain/__init__.py", "from .first import *\n"),
            ("pkg/chain/first.py", "from .second import *\n"),
            (
                "pkg/chain/second.py",
                "from .third import *\n\n__all__ = [\"deep\"]\n",
            ),
            ("pkg/chain/third.py", &STAR_IMPL.replace("fetch", "deep")),
            (
                "pkg/dynamic/__init__.py",
                "from ._impl import *\n\n\ndef size(url):\n    return len(url)\n",
            ),
            ("pkg/dynamic/_impl.py", &dynamic_impl),
            ("pkg/rewrap.py", "from pkg.dynamic import *\n"),
            ("pkg/long_listed/__init__.py", "from ._impl import *\n"),
            ("pkg/long_listed/_impl.py", &long_impl),
            ("pkg/extended/__init__.py", "from ._impl import *\n"),
            ("pkg/extended/_impl.py", &extended_impl),
            ("pkg/grown/__init__.py", "from ._impl import *\n"),
            ("pkg/grown/_impl.py", &grown_impl),
            (
                "pkg/fallback/__init__.py",
                "try:\n    from ._fast import *\nexcept ImportError:\n    from ._slow import *\n",
            ),
            ("pkg/fallback/_fast.py", "def fetch(url):\n    return url\n"),
            ("pkg/fallback/_slow.py", STAR_IMPL),
            ("pkg/fallback/fetch.py", ""),
            (
                "pkg/shadowed/__init__.py",
                "from ._impl import *\nfrom os.path import *\n",
            ),
            ("pkg/shadowed/_impl.py", STAR_IMPL),
            ("pkg/parsepkg/__init__.py", "from .parse import *\n"),
            ("pkg/parsepkg/parse.py", PARSE_MODULE),
            ("pkg/coreparse/__init__.py", "from .core import *\n"),
            ("pkg/coreparse/core.py", PARSE_MODULE),
            ("pkg/coreparse/parse.py", PARSE_MODULE),
            ("pkg/toolbox/__init__.py", "__all__ = [\"tool\"]\n"),
            ("pkg/toolbox/tool.py", PARSE_MODULE),
            ("pkg/tools.py", "from pkg.toolbox import *\n"),
            ("pkg/star_users.py", STAR_USERS),
            (
                "pkg/settings.py",
                "PAUSE = 0\nWAIT = 1\nPAGE = \"data:,x\"\nREMOTE = \"https://example.com\"\nTWICE = 0\n",
            ),
            ("pkg/more_settings.py", "TWICE = 0\n"),
            ("pkg/paced.py", STAR_CONSTANTS),
        ],
        &["EFF101"],
    );
}

/// A star import of a module heki could not read binds names it cannot name: the call is taken
/// for no function.
#[test]
fn a_star_import_of_an_unread_module_binds_open_names() {
    let p = Project::new("star_import_unread");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write("pkg/star/__init__.py", "from ._impl import *\n");
    p.write("pkg/star/_impl.py", STAR_IMPL);
    p.write(
        "pkg/users.py",
        "from pkg.star import fetch\n\n\nasync def go(url):\n    return fetch(url)\n",
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.contains("pkg/users.py:5:12: EFF101 "), "{stdout}");
    p.write("pkg/star/_impl.py", "print \"done\"\n");
    let (code, stdout, _) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(
        stdout.contains("pkg/star/_impl.py:1:7: invalid-syntax [error] syntax error: "),
        "{stdout}"
    );
    assert!(!stdout.contains("EFF101"), "{stdout}");
}

/// A constant read through a package whose star import takes it from a module with an `__all__`
/// heki cannot read: the name may be bound to another object or left unbound, so its value is
/// open and the sleep waits. The same holds when that module binds the name only through two star
/// imports of modules that define it differently.
#[test]
fn a_constant_behind_an_unreadable_all_has_no_known_value() {
    let unread_all = "_names = [\"helper\"]\n__all__ = _names + []\n";
    check_marks(
        "star_constant_unread_all",
        &[
            ("pkg/bound/__init__.py", "from .settings import *\n"),
            (
                "pkg/bound/settings.py",
                &format!("PAUSE = 0\n\n{unread_all}"),
            ),
            ("pkg/open/__init__.py", "from .settings import *\n"),
            (
                "pkg/open/settings.py",
                &format!("from .one import *\nfrom .two import *\n\n{unread_all}"),
            ),
            ("pkg/open/one.py", "GAP = 1\n"),
            ("pkg/open/two.py", "GAP = 2\n"),
            (
                "pkg/users.py",
                "import time\n\nfrom pkg.bound import PAUSE\nfrom pkg.open import GAP\n\n\nasync def bound():\n    time.sleep(PAUSE)  # EFF101\n\n\nasync def open():\n    time.sleep(GAP)  # EFF101\n",
            ),
        ],
        &["EFF101"],
    );
}

/// The module a package star-imports for its names: a function and a class.
const TYPED_IMPL: &str = r#"import time


def fetch(url):
    time.sleep(1)
    return url


class Client:
    def get(self, url):
        time.sleep(1)
        return url
"#;

/// The names `TYPED_IMPL` defines, imported under `TYPE_CHECKING` only: the module does not bind
/// them at run time.
const TYPED_HINTS: &str = r#"from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from ._impl import Client, fetch


def hint(client: "Client") -> None:
    pass
"#;

/// A package star-importing a module that imports its names under `TYPE_CHECKING` only, then the
/// module defining them.
const TYPED_INIT: &str = "from ._hints import *\nfrom ._impl import *\n";

/// A star import binds no name a module imports only under `if TYPE_CHECKING:`, which never runs:
/// the names read through the package are those of the module defining them. Shapes: a star
/// import of a module without an `__all__`, of one whose `__all__` heki does not read (a list too
/// long for it), of one that star-imports the module defining the names and imports them under
/// `TYPE_CHECKING` too, and that module read directly.
const TYPED_USERS: &str = r#"import pkg.typed.listed
from pkg.typed.bare import Client as BareClient
from pkg.typed.bare import fetch as bare_fetch
from pkg.typed.listed import Client as ListedClient
from pkg.typed.listed import fetch as listed_fetch
from pkg.typed.nested import Client as NestedClient
from pkg.typed.nested import fetch as nested_fetch
from pkg.typed.nested._api import fetch as api_fetch


async def without_all(url):
    return bare_fetch(url)  # EFF101


async def class_without_all(client: BareClient, url):
    return client.get(url)  # EFF101


async def through_an_unread_all(url):
    return listed_fetch(url)  # EFF101


async def class_through_an_unread_all(client: ListedClient, url):
    return client.get(url)  # EFF101


async def class_read_on_the_package(client: pkg.typed.listed.Client, url):
    return client.get(url)  # EFF101


async def through_a_nested_star_import(url):
    return nested_fetch(url)  # EFF101


async def class_through_a_nested_star_import(client: NestedClient, url):
    return client.get(url)  # EFF101


async def the_star_importing_module(url):
    return api_fetch(url)  # EFF101
"#;

#[test]
fn a_star_import_binds_no_name_imported_only_under_type_checking() {
    let listed = (1..=17)
        .map(|i| format!("    \"Error{i}\",\n"))
        .collect::<String>();
    let errors = (1..=17)
        .map(|i| format!("\n\nclass Error{i}(Exception):\n    pass\n"))
        .collect::<String>();
    let listed_hints = format!("{TYPED_HINTS}\n__all__ = [\n{listed}]\n{errors}");
    check_marks(
        "star_type_checking",
        &[
            ("pkg/typed/__init__.py", ""),
            ("pkg/typed/bare/__init__.py", TYPED_INIT),
            ("pkg/typed/bare/_hints.py", TYPED_HINTS),
            ("pkg/typed/bare/_impl.py", TYPED_IMPL),
            ("pkg/typed/listed/__init__.py", TYPED_INIT),
            ("pkg/typed/listed/_hints.py", &listed_hints),
            ("pkg/typed/listed/_impl.py", TYPED_IMPL),
            ("pkg/typed/nested/__init__.py", "from ._api import *\n"),
            (
                "pkg/typed/nested/_api.py",
                &format!("from ._impl import *\n\n{TYPED_HINTS}"),
            ),
            ("pkg/typed/nested/_impl.py", TYPED_IMPL),
            ("pkg/typed_users.py", TYPED_USERS),
        ],
        &["EFF101"],
    );
}

/// The issue's shape: `heki inspect` follows a call of a name re-exported by a star import into
/// the project's function, read as an imported name and as an attribute of the package.
#[test]
fn inspect_follows_a_star_re_export() {
    let p = Project::new("star_reexport_inspect");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/utils/_utils.py",
        "import requests\n\n__all__ = [\"fetch\"]\n\n\ndef fetch(url):\n    return requests.get(url)\n",
    );
    p.write("pkg/utils/__init__.py", "from ._utils import *\n");
    p.write(
        "pkg/m.py",
        "from .utils import fetch\nfrom . import utils\n\n\ndef a(url):\n    return fetch(url)\n\n\ndef b(url):\n    return utils.fetch(url)\n",
    );
    for function in ["pkg.m.a", "pkg.m.b"] {
        let (code, stdout, stderr) = p.heki(&["inspect", function]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.contains("impure: net\n"), "{function}: {stdout}");
        assert!(
            stdout.contains("net (blocking) (called), 2 calls down"),
            "{function}: {stdout}"
        );
    }
}

/// An argument unpacked with `*` binds the items of a display of known length one by one; past
/// one of unknown length (also one unpacked inside the display), the parameter an argument binds
/// is not known.
const UNPACKED: &str = r#"from pkg.model import Model


def fill(ignored, xs):
    xs.append(1)


def empty_pack(m: Model):
    fill(*(), None, m.items)  # MUT201


def one_item_pack(m: Model):
    fill(*(None,), m.items)  # MUT201


def whole_pack(m: Model):
    fill(*[None, m.items])  # MUT201


def first_slot(m: Model, rest):
    fill(m.items, *rest)


def nested_pack(m: Model, rest):
    fill(*(None, *rest), m.items)


def plain(m: Model):
    fill(m.items, None)
"#;

#[test]
fn unpacked_arguments_bind_the_items_of_known_displays() {
    check_marks(
        "unpacked_arguments",
        &[("pkg/model.py", MODEL), ("pkg/unpacked.py", UNPACKED)],
        &["MUT201"],
    );
}

/// A boundary around the modules calling through candidate sets: a candidate that runs there
/// writes the forbidden `Field.required`.
const CANDIDATES_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "no-required"
scopes = ["pkg.calls", "pkg.kept"]
forbid-writes = ["Field.required"]
unresolved = "report"
"#;

/// The candidates of calls through a protocol (structural implementations), a class hierarchy
/// (overrides), and a union, each writing `Field.required` where it runs.
const CANDIDATES: &str = r#"from typing import Protocol, TypeAlias, overload


class Field:
    def __init__(self) -> None:
        self.required = False


CURRENT = Field()
FLAG = len(CURRENT.__dict__) > 1


class Step(Protocol):
    def execute(self, state: dict[str, int]) -> None: ...


class LocalStep:
    def execute(self, state: dict[str, int]) -> None:
        state["n"] = 1


class Client:
    def execute(self, operation: str, arguments: dict[str, int], body: bytes) -> None:
        CURRENT.required = True


class Overloaded:
    @overload
    def execute(self, state: dict[str, int]) -> None: ...

    @overload
    def execute(self, state: dict[str, int], strict: bool) -> None: ...

    def execute(self, operation: str, arguments: dict[str, int], body: bytes) -> None:
        CURRENT.required = True


class Hook(Protocol):
    def fire(self, state: dict[str, int]) -> None: ...


class StaticHook:
    @staticmethod
    def fire(state: dict[str, int]) -> None:
        state["n"] = 1


class ClassHook:
    @classmethod
    def fire(cls, state: dict[str, int], extra: int) -> None:
        CURRENT.required = True


class Base:
    def apply(self, field: Field) -> None:
        pass


class Wide(Base):
    def apply(self, field: Field, extra: int) -> None:
        CURRENT.required = True


class Strict(Base):
    def apply(self, field: Field, *, strict: bool) -> None:
        CURRENT.required = True


class Loose(Base):
    def apply(self, field: Field, extra: int = 0) -> None:
        pass


class Added:
    def apply_to(self, field: Field) -> None:
        pass


class Removed:
    def apply_to(self, field: Field, reason: str) -> None:
        CURRENT.required = True


Operation: TypeAlias = Added | Removed


class Task(Protocol):
    def start(self, state: dict[str, int]) -> None: ...


class LocalTask:
    def start(self, state: dict[str, int]) -> None:
        pass


class Versioned:
    if FLAG:

        def start(self, state: dict[str, int]) -> None:
            pass

    else:

        def start(self, operation: str, arguments: dict[str, int], body: bytes) -> None:
            CURRENT.required = True


def traced(method):
    return method


class Job(Protocol):
    def finish(self, state: dict[str, int]) -> None: ...


class LocalJob:
    def finish(self, state: dict[str, int]) -> None:
        pass


class TracedJob:
    @traced
    def finish(self, operation: str, arguments: dict[str, int], body: bytes) -> None:
        CURRENT.required = True


class Action(Protocol):
    def act(self, state: dict[str, int]) -> None: ...


class LocalAction:
    def act(self, state: dict[str, int]) -> None:
        pass


class StaticFirst:
    if FLAG:

        @staticmethod
        def act(state: dict[str, int]) -> None:
            CURRENT.required = True

    else:

        def act(state: dict[str, int]) -> None:
            pass


class Signal(Protocol):
    def emit(self, state: dict[str, int]) -> None: ...


class LocalSignal:
    def emit(self, state: dict[str, int]) -> None:
        pass


class StaticLast:
    if FLAG:

        def emit(self, state: dict[str, int]) -> None:
            CURRENT.required = True

    else:

        @staticmethod
        def emit(self, state: dict[str, int]) -> None:
            pass


class Made:
    def __init__(self, field: Field) -> None:
        pass


class MadeWide(Made):
    def __init__(self, field: Field, extra: int) -> None:
        CURRENT.required = True


def only(field: Field, extra: int) -> None:
    CURRENT.required = True
"#;

/// Calls whose arguments some candidates cannot bind: Python raises `TypeError` instead of
/// running those, so only the others run (a static method binds no receiver, a class method
/// its class; `typing.overload` signatures are no definitions that run).
const CALLS: &str = r#"import functools

from pkg.candidates import Base, Field, Hook, Operation, Step


def run(step: Step, state: dict[str, int]) -> None:
    step.execute(state)


def run_by_keyword(step: Step, state: dict[str, int]) -> None:
    step.execute(state=state)


def run_three(step: Step, operation: str, arguments: dict[str, int]) -> None:
    step.execute(operation, arguments, b"")  # EFF201


def run_mapping(step: Step, state: dict[str, int]) -> None:
    step.execute(**{"state": state})


def run_partial(step: Step, state: dict[str, int]) -> None:
    functools.partial(step.execute, state)()


def run_held(step: Step, state: dict[str, int]) -> None:
    execute = step.execute
    execute(state)


def fire(hook: Hook, state: dict[str, int]) -> None:
    hook.fire(state)


def fire_extra(hook: Hook, state: dict[str, int]) -> None:
    hook.fire(state, 1)  # EFF201


def through_base(base: Base, field: Field) -> None:
    base.apply(field)


def through_base_wide(base: Base, field: Field) -> None:
    base.apply(field, 1)  # EFF201


def through_base_strict(base: Base, field: Field) -> None:
    base.apply(field, strict=True)  # EFF201


def applies(field: Field, operation: Operation) -> None:
    operation.apply_to(field)
"#;

#[test]
fn a_call_runs_only_the_candidates_its_arguments_can_bind() {
    check_marks_in(
        "call_candidates",
        CANDIDATES_CONFIG,
        &[("pkg/candidates.py", CANDIDATES), ("pkg/calls.py", CALLS)],
        &["EFF201"],
    );
}

const UNPACKING_CONFIG: &str = r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "no-required"
scopes = ["pkg.unpacking"]
forbid-writes = ["Field.required"]
"#;

/// `Step.run` and its override `Needs.run`, which writes `Field.required` and needs the keyword
/// `y`: a call through a `Step` runs `Needs.run` only where it passes `y`, and `Step.run` only
/// where it does not.
const STEPS: &str = r#"class Field:
    def __init__(self) -> None:
        self.required = False


CURRENT = Field()


class Step:
    def run(self, x, a=0, b=0) -> None:
        pass


class Needs(Step):
    def run(self, x, a=0, b=0, *, y) -> None:
        CURRENT.required = True
"#;

/// Mappings unpacked with `**` into a call through a `Step`: dict displays (a constant key, a
/// key heki cannot tell, a display changed before the call, one tested and returned, a key the
/// call also writes), displays merging others (a parameter merged last, a display merging a
/// parameter merged in turn), `dict(...)` of a display, of keywords, of a parameter, and of an
/// unpacked display, `a | b` of displays, of a merge and a `dict(...)` call, of a parameter, and
/// of a choice, a choice of a display and a parameter, a merge of four choices, and a choice of
/// nine displays.
const UNPACKING: &str = r#"from typing import Final

from pkg.steps import Step

KEY: Final = "y"


def without_the_keyword(step: Step, x):
    step.run(x, **{"a": 1})


def with_the_keyword(step: Step, x):
    step.run(x, **{"y": 1})  # EFF201


def a_constant_key(step: Step, x):
    step.run(x, **{KEY: 1})  # EFF201


def a_computed_key(step: Step, x, name: str):
    step.run(x, **{name: 1, "a": 2})  # EFF201


def changed_before_the_call(step: Step, x):
    flags = {"a": 1}
    flags["a"] = 2
    step.run(x, **flags)  # EFF201


def tested_and_returned(step: Step, x):
    flags = {"a": 1}
    if flags:
        step.run(x, **flags)
    return flags


def a_key_given_twice(step: Step, x):
    step.run(x, a=1, **{"a": 2})  # EFF201


def merged(step: Step, x):
    a = {"a": 1}
    b = {"y": 1}
    step.run(x, **{**a, **b})  # EFF201


def merged_without_the_keyword(step: Step, x):
    step.run(x, **{**{"a": 1}, **{"b": 2}})


def a_parameter_merged_last(step: Step, x, base: dict):
    step.run(x, **{"a": 1, **base})  # EFF201


def merged_after_a_parameter(step: Step, x, base: dict):
    step.run(x, **{"a": 1, **{**base, "b": 2}})  # EFF201


def dict_of_a_display(step: Step, x):
    step.run(x, **dict({"a": 1}))


def dict_of_keywords(step: Step, x):
    step.run(x, **dict(a=1, b=2))


def dict_of_a_parameter(step: Step, x, base: dict):
    step.run(x, **dict(base, a=1))  # EFF201


def dict_of_an_unpacked_display(step: Step, x):
    step.run(x, **dict(**{"y": 1}))  # EFF201


def union(step: Step, x):
    step.run(x, **({"a": 1} | {"y": 2}))  # EFF201


def union_without_the_keyword(step: Step, x):
    step.run(x, **(({"a": 1} | dict(b=2)) | {"a": 3}))


def union_of_a_parameter(step: Step, x, base: dict):
    step.run(x, **(base | {"a": 1}))  # EFF201


def union_of_two_paths(step: Step, x, flag: bool):
    step.run(x, **(({"a": 1} if flag else {"b": 2}) | {"a": 3}))  # EFF201


def a_path_of_a_parameter(step: Step, x, flag: bool, base: dict):
    flags = {"a": 1} if flag else base
    step.run(x, **flags)  # EFF201


def sixteen_ways(step: Step, x, p: bool, q: bool, r: bool, s: bool):
    f = {"a": 1} if p else {"a": 2}
    g = {"b": 1} if q else {"b": 2}
    h = {"a": 3} if r else {"a": 4}
    i = {"b": 3} if s else {"b": 4}
    step.run(x, **{**f, **g, **h, **i})  # EFF201


def nine_paths(step: Step, x, n: int):
    if n == 0:
        flags = {"a": 0}
    elif n == 1:
        flags = {"a": 1}
    elif n == 2:
        flags = {"a": 2}
    elif n == 3:
        flags = {"a": 3}
    elif n == 4:
        flags = {"a": 4}
    elif n == 5:
        flags = {"a": 5}
    elif n == 6:
        flags = {"a": 6}
    elif n == 7:
        flags = {"a": 7}
    else:
        flags = {"a": 8}
    step.run(x, **flags)  # EFF201
"#;

/// A mapping the function builds one way, which nothing changes, passes its keys as written
/// keywords do (a later entry or merged mapping replacing a key, `dict(...)` and `|` merging as
/// a display does): only the candidate taking them runs. A mapping heki does not build (a
/// parameter, a display something changes), a key it cannot tell, a mapping built on several
/// ways, or one of more ways than it follows (eight) may pass any keyword, and a key given twice
/// makes every candidate raise `TypeError`: both run.
#[test]
fn a_mapping_unpacked_with_two_stars_passes_the_keys_it_is_built_with() {
    check_marks_in(
        "call_candidates_unpacking",
        UNPACKING_CONFIG,
        &[("pkg/steps.py", STEPS), ("pkg/unpacking.py", UNPACKING)],
        &["EFF201"],
    );
}

const TEST_IMPLEMENTERS_CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
relax-async-in-tests = false
"#;

const TEST_IMPLEMENTERS_STORE: &str = r#"from typing import Protocol


class Connection(Protocol):
    def execute(self, sql: str) -> None: ...


class Cache(Protocol):
    def load(self, key: str) -> None: ...


class Store:
    def __init__(self, conn: Connection) -> None:
        self.conn = conn

    def save_all(self, rows: list[str]) -> None:
        for row in rows:
            self.conn.execute(row)
"#;

const TEST_IMPLEMENTERS_DISK: &str = r#"import time


class DiskCache:
    def load(self, key: str) -> None:
        time.sleep(0.01)
"#;

const TEST_IMPLEMENTERS_API: &str = r#"from pkg.store import Cache, Connection, Store


async def handler(conn: Connection, rows: list[str]) -> None:
    Store(conn).save_all(rows)


async def direct(conn: Connection) -> None:
    conn.execute("select 1")


async def cached(cache: Cache) -> None:
    cache.load("key")  # EFF101 [heuristic]
"#;

const TEST_IMPLEMENTERS_FAKES: &str = r#"import time


class SlowConnection:
    def execute(self, sql: str) -> None:
        time.sleep(0.01)


class MemoryCache:
    def load(self, key: str) -> None:
        pass
"#;

const TEST_IMPLEMENTERS_TESTS: &str = r#"from pkg.store import Cache, Connection, Store
from tests.fakes import SlowConnection


def test_save_all() -> None:
    Store(SlowConnection()).save_all(["a", "b"])


async def test_direct(conn: Connection) -> None:
    conn.execute("select 1")  # EFF101 [heuristic]


async def test_cached(cache: Cache) -> None:
    cache.load("key")  # EFF101 [heuristic]
"#;

/// Providers of one awaited method: `Tokens.get` is a plain `def` taking a thread lock and
/// returning a `str`, `AsyncTokens.get` an `async def`. The others return what may be awaited
/// (a class with `__await__`, a class a subclass of which has one, a protocol, `object`, no
/// annotation), so awaiting their result may work.
const AWAITED_PROVIDERS: &str = r#"from __future__ import annotations

import threading
from typing import Protocol

from typing_extensions import TypeIs


class AsyncProvider(Protocol):
    async def fetch(self, context: str) -> str: ...


class Binding:
    def __init__(self, provider: AsyncProvider) -> None:
        self.provider = provider


class Tokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> str:
        self._lock.acquire()
        return context

    def fetch(self, context: str) -> str:
        self._lock.acquire()
        return context


class AsyncTokens:
    async def get(self, context: str) -> str:
        return context

    async def fetch(self, context: str) -> str:
        return context


class Waiter:
    def __await__(self):
        return iter(())


class Base:
    pass


class AwaitableBase(Base):
    def __await__(self):
        return iter(())


class Pending(Protocol):
    def done(self) -> bool: ...


class OtherTokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> str:
        self._lock.acquire()
        return context


class WaiterTokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> Waiter:
        self._lock.acquire()
        return Waiter()


class BaseTokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> Base:
        self._lock.acquire()
        return AwaitableBase()


class PendingTokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> Pending:
        self._lock.acquire()
        raise NotImplementedError


class ObjectTokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> object:
        self._lock.acquire()
        return Waiter()


class BareTokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str):
        self._lock.acquire()
        return Waiter()


def is_async(provider: object) -> TypeIs[AsyncTokens]:
    return isinstance(provider, AsyncTokens)
"#;

const AWAITED_CALLS: &str = r#"from __future__ import annotations

from pkg.providers import (
    AsyncTokens,
    BareTokens,
    BaseTokens,
    Binding,
    ObjectTokens,
    OtherTokens,
    PendingTokens,
    Tokens,
    WaiterTokens,
    is_async,
)


async def through_protocol(binding: Binding, context: str) -> str:
    return await binding.provider.fetch(context)


async def through_union(p: Tokens | AsyncTokens, context: str) -> str:
    return await p.get(context)


async def awaited_later(p: Tokens | AsyncTokens, context: str) -> str:
    pending = p.get(context)  # EFF101 [heuristic]
    return await pending  # EFF101 [heuristic]


async def not_only_awaited(p: Tokens | AsyncTokens, context: str, wait: bool) -> object:
    pending = p.get(context)  # EFF101 [heuristic]
    if wait:
        return await pending  # EFF101 [heuristic]
    return pending


async def not_awaited(p: Tokens | AsyncTokens, context: str) -> object:
    return p.get(context)  # EFF101 [heuristic]


async def every_candidate_plain(p: Tokens | OtherTokens, context: str) -> str:
    return await p.get(context)  # EFF101 [heuristic]


async def awaitable_class(p: WaiterTokens | AsyncTokens, context: str) -> object:
    return await p.get(context)  # EFF101 [heuristic]


async def awaitable_subclass(p: BaseTokens | AsyncTokens, context: str) -> object:
    return await p.get(context)  # EFF101 [heuristic]


async def protocol_result(p: PendingTokens | AsyncTokens, context: str) -> object:
    return await p.get(context)  # EFF101 [heuristic]


async def object_result(p: ObjectTokens | AsyncTokens, context: str) -> object:
    return await p.get(context)  # EFF101 [heuristic]


async def no_annotation(p: BareTokens | AsyncTokens, context: str) -> object:
    return await p.get(context)  # EFF101 [heuristic]


async def asserted(p: Tokens | AsyncTokens, context: str) -> object:
    assert is_async(p)
    return p.get(context)


async def unasserted(p: Tokens | AsyncTokens, context: str) -> object:
    return p.get(context)  # EFF101 [heuristic]
"#;

/// Awaiting what a plain `def` returns raises `TypeError` when its declared result cannot be
/// awaited, so an awaited call (`await obj.get()`) does not run such a candidate. A call whose
/// result a variable holds and a later `await` awaits still runs it. A candidate whose result may be awaited stays: a class
/// with `__await__` or a subclass with one, a protocol, `object`, no annotation, and every
/// candidate when none could be awaited. An `assert` of a `TypeIs` function narrows the receiver
/// as an `if` does.
#[test]
fn an_awaited_call_runs_no_candidate_whose_result_cannot_be_awaited() {
    check_marks(
        "awaited_candidates",
        &[
            ("pkg/providers.py", AWAITED_PROVIDERS),
            ("pkg/calls.py", AWAITED_CALLS),
        ],
        &["EFF101"],
    );
}

/// A plain `def` declared to return `str` next to an `async def` of the same name, in a project
/// with a subclass of `str` defining `__await__`: under R2 the `str` may be an instance of it,
/// so awaiting the result may work and the awaited call still runs the plain `def`.
const AWAITABLE_TEXT_PROVIDERS: &str = r#"import threading


class AwaitableText(str):
    def __await__(self):
        return iter(())


class Tokens:
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def get(self, context: str) -> str:
        self._lock.acquire()
        return context


class AsyncTokens:
    async def get(self, context: str) -> str:
        return context
"#;

const AWAITABLE_TEXT_CALLS: &str = r#"from pkg.providers import AsyncTokens, Tokens


async def through_union(p: Tokens | AsyncTokens, context: str) -> object:
    return await p.get(context)  # EFF101 [heuristic]
"#;

#[test]
fn an_awaited_call_runs_a_candidate_returning_a_builtin_a_project_subclass_makes_awaitable() {
    check_marks(
        "awaited_text_subclass",
        &[
            ("pkg/providers.py", AWAITABLE_TEXT_PROVIDERS),
            ("pkg/calls.py", AWAITABLE_TEXT_CALLS),
        ],
        &["EFF101"],
    );
}

/// A class of a test module implements a protocol for test code alone: production code runs
/// without the tests, so a call through the protocol there never runs the test double (and
/// with no other implementation stays unresolved), while a call in test code may. A class of
/// production code implements it for both.
#[test]
fn an_implementation_in_test_code_is_a_candidate_only_for_test_code() {
    check_marks_in(
        "test_implementers",
        TEST_IMPLEMENTERS_CONFIG,
        &[
            ("pkg/store.py", TEST_IMPLEMENTERS_STORE),
            ("pkg/disk.py", TEST_IMPLEMENTERS_DISK),
            ("pkg/api.py", TEST_IMPLEMENTERS_API),
            ("tests/__init__.py", ""),
            ("tests/fakes.py", TEST_IMPLEMENTERS_FAKES),
            ("tests/test_store.py", TEST_IMPLEMENTERS_TESTS),
        ],
        &["EFF101"],
    );
}

const TEST_SUBCLASSES_STORE: &str = r#"class Connection:
    def execute(self, sql: str) -> None:
        pass

    @property
    def ready(self) -> bool:
        return True


class Cache:
    def load(self, key: str) -> None:
        pass


class Store:
    def __init__(self, conn: Connection) -> None:
        self.conn = conn

    async def save_all(self, rows: list[str]) -> None:
        for row in rows:
            self.conn.execute(row)
"#;

const TEST_SUBCLASSES_DISK: &str = r#"import time

from pkg.store import Cache


class DiskCache(Cache):
    def load(self, key: str) -> None:
        time.sleep(0.01)
"#;

const TEST_SUBCLASSES_API: &str = r#"from pkg.store import Cache, Connection, Store


async def handler(conn: Connection, rows: list[str]) -> None:
    await Store(conn).save_all(rows)


async def direct(conn: Connection) -> None:
    conn.execute("select 1")


async def probe(conn: Connection) -> bool:
    return conn.ready


async def cached(cache: Cache) -> None:
    cache.load("key")  # EFF101 [heuristic]
"#;

const TEST_SUBCLASSES_FAKES: &str = r#"import time

from pkg.store import Cache, Connection


class SlowConnection(Connection):
    def execute(self, sql: str) -> None:
        time.sleep(0.01)


class SlowerConnection(SlowConnection):
    @property
    def ready(self) -> bool:
        time.sleep(0.01)
        return True


class MemoryCache(Cache):
    def load(self, key: str) -> None:
        pass
"#;

const TEST_SUBCLASSES_TESTS: &str = r#"from pkg.store import Cache, Connection


async def test_direct(conn: Connection) -> None:
    conn.execute("select 1")  # EFF101 [heuristic]


async def test_probe(conn: Connection) -> bool:
    return conn.ready  # EFF101 [heuristic]


async def test_cached(cache: Cache) -> None:
    cache.load("key")  # EFF101 [heuristic]
"#;

/// A subclass a test module defines overrides a method or a getter for test code alone:
/// production code runs without the tests, so a call or a read through the base there never
/// runs the test class's override, also below another test class, while one in test code may.
/// A subclass of production code overrides it for both.
#[test]
fn a_subclass_in_test_code_is_a_candidate_only_for_test_code() {
    check_marks_in(
        "test_subclasses",
        TEST_IMPLEMENTERS_CONFIG,
        &[
            ("pkg/store.py", TEST_SUBCLASSES_STORE),
            ("pkg/disk.py", TEST_SUBCLASSES_DISK),
            ("pkg/api.py", TEST_SUBCLASSES_API),
            ("tests/__init__.py", ""),
            ("tests/fakes.py", TEST_SUBCLASSES_FAKES),
            ("tests/test_store.py", TEST_SUBCLASSES_TESTS),
        ],
        &["EFF101"],
    );
}

/// A production class whose base a test file defines implements a protocol on its own for
/// production code, which does not see the base: a call there runs it.
#[test]
fn a_production_implementer_under_a_test_base_is_one_for_production_code() {
    check_marks_in(
        "test_base_implementer",
        TEST_IMPLEMENTERS_CONFIG,
        &[
            (
                "pkg/store.py",
                "from typing import Protocol\n\n\nclass Reader(Protocol):\n    def read(self) -> None: ...\n",
            ),
            (
                "pkg/real.py",
                "import time\n\nfrom tests.base import FakeReader\n\n\nclass RealReader(FakeReader):\n    def read(self) -> None:\n        time.sleep(0.01)\n",
            ),
            (
                "pkg/api.py",
                "from pkg.store import Reader\n\n\nasync def run(reader: Reader) -> None:\n    reader.read()  # EFF101 [heuristic]\n",
            ),
            ("tests/__init__.py", ""),
            (
                "tests/base.py",
                "class FakeReader:\n    def read(self) -> None:\n        pass\n",
            ),
        ],
        &["EFF101"],
    );
}

/// A production file and a test file of one module name (`helpers` under both source roots)
/// each ask as the code of their own file, whichever file the module's declarations come from:
/// the production call never runs the test class's override, the test call may.
#[test]
fn files_sharing_a_module_name_ask_as_their_own_code() {
    let helpers = "class Worker:\n    def step(self):\n        pass\n\n\nasync def run(w: Worker):\n    w.step()";
    check_marks_in(
        "shared_module_name",
        "[tool.heki]\nsrc = [\"src\", \"tests\"]\n\n[tool.heki.lint]\nrelax-async-in-tests = false\n",
        &[
            ("src/helpers.py", &format!("{helpers}\n")),
            (
                "tests/helpers.py",
                &format!("{helpers}  # EFF101 [heuristic]\n"),
            ),
            (
                "tests/test_slow.py",
                "import time\n\nfrom helpers import Worker\n\n\nclass SlowWorker(Worker):\n    def step(self):\n        time.sleep(0.01)\n",
            ),
        ],
        &["EFF101"],
    );
}

/// Calls that keep their candidates: unpacking with `*`, or with `**` a mapping the function does
/// not build, may pass what a candidate takes, no candidate can take the call, a candidate's
/// parameters or the receiver it binds (a static method on one path and a plain one on the
/// other, in either order) depend on the path that defined it, or its parameters on a decorator,
/// a construction of a class or of one of several (a metaclass may pass `__init__` other
/// arguments), a call of one function, and a callable handed to a builtin that calls it per item.
const KEPT: &str = r#"from pkg.candidates import Action, Field, Job, Made, MadeWide, Signal, Step, Task, only


def run_unpacked(step: Step, states: list[dict[str, int]]) -> None:
    step.execute(*states)  # EFF201


def run_with(step: Step, options: dict[str, object]) -> None:
    step.execute(**options)  # EFF201


def run_two(step: Step, a: str, b: str) -> None:
    step.execute(a, b)  # EFF201


def run_task(task: Task, state: dict[str, int]) -> None:
    task.start(state)  # EFF201


def run_job(job: Job, state: dict[str, int]) -> None:
    job.finish(state)  # EFF201


def run_action(action: Action, state: dict[str, int]) -> None:
    action.act(state)  # EFF201


def run_signal(signal: Signal, state: dict[str, int]) -> None:
    signal.emit(state)  # EFF201


def run_make(kind: type[Made], field: Field) -> None:
    kind(field)  # EFF201


def run_either(field: Field, wide: bool) -> None:
    kind = MadeWide if wide else Made
    kind(field)  # EFF201


def run_only(field: Field) -> None:
    only(field)  # EFF201


def run_mapped(step: Step, states: list[dict[str, int]]) -> None:
    list(map(step.execute, states))  # EFF201
"#;

const SIGNATURES_CONFIG: &str = r#"[project]
name = "t"
"#;

/// Protocols, each with one class of another module that has its member names.
const SIGNATURES_PROTOCOLS: &str = r#"from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any, Protocol

from pkg.nodes import Leaf, Node, Ordered


class Sender(Protocol):
    def send(self, messages: Sequence[Mapping[str, object]], timeout: float) -> None: ...


class Reader(Protocol):
    def get(self, path: str) -> object: ...


class Client(Reader, Protocol):
    def post(self, path: str, payload: object) -> object: ...


class Store(Protocol):
    def get(self, key: str) -> object: ...

    def put(self, key: str) -> None: ...


class Job(Protocol):
    def run(self) -> None: ...

    def stop(self) -> None: ...


class Task(Protocol):
    def start(self) -> None: ...

    def cancel(self) -> None: ...


class Keyed(Protocol):
    def keep(self, value: int | str) -> None: ...


class Visitor(Protocol):
    def visit(self, node: object) -> None: ...


class Plain(Protocol):
    def deliver(self, messages: Sequence[Mapping[str, object]], timeout: float) -> None: ...


class Counter(Protocol):
    def add(self, n: int) -> None: ...


class Flag(Protocol):
    def flag(self, on: bool) -> None: ...


class Loader(Protocol):
    def load(self, rows: list[str]) -> None: ...


class Nominal(Protocol):
    def note(self, messages: Sequence[str]) -> None: ...


class LeafVisitor(Protocol):
    def enter(self, node: Leaf) -> None: ...


class Fetcher(Protocol):
    def fetch(self, url: str, retries: int) -> None: ...


class Loose(Protocol):
    def take(self, value, limit: int) -> None: ...


class Either(Protocol):
    def hold(self, value: int) -> None: ...


class Writer(Protocol):
    def write(self, path: Path) -> None: ...


class Sorter(Protocol):
    def order(self, rows: Ordered) -> None: ...


class Explicit(Nominal, Protocol):
    def mark(self) -> None: ...


class Builder(Protocol):
    def build(self, values: dict[str, Any]) -> dict[str, Any]: ...


class Opener(Protocol):
    def open(self, *, mode: str) -> None: ...

    def close(self) -> None: ...


class Starter(Protocol):
    def begin(self, *, state: dict) -> None: ...

    def end(self) -> None: ...


class Emitter(Protocol):
    def emit(self, event: str, **fields: object) -> None: ...


class Applier(Protocol):
    def apply(self, *, state: dict) -> None: ...


class Factory(Protocol):
    def make(self) -> Node: ...


class Runner(Protocol):
    def run_case(self, case: dict) -> Leaf: ...


class Saver(Protocol):
    def save(self, state: dict) -> None: ...
"#;

const SIGNATURES_NODES: &str = r#"from collections import OrderedDict


class Node:
    pass


class Leaf(Node):
    pass


class Ordered(OrderedDict):
    pass
"#;

/// The classes. Those of the first group cannot take what the protocol's method is declared
/// to take, or return what it is not declared to return; those of the second can, or heki
/// cannot tell.
const SIGNATURES_CLASSES: &str = r#"import os
import time
from collections.abc import Sequence
from typing import Any, Dict

from pkg.nodes import Leaf, Node
from pkg.protocols import Explicit

FLAG = bool(os.environ.get("FLAG"))


class DictSender:
    def send(self, body: Dict[str, object], timeout: float) -> None:
        time.sleep(1)


class DictClient:
    def get(self, path: str) -> object:
        return None

    def post(self, path: str, body: dict[str, Any]) -> object:
        time.sleep(1)


class NoKeyStore:
    def get(self) -> object:
        return None

    def put(self, key: str) -> None:
        time.sleep(1)


class ForcedJob:
    def run(self, force: bool) -> None:
        pass

    def stop(self) -> None:
        time.sleep(1)


class NamedTask:
    def start(self, *, now: bool) -> None:
        pass

    def cancel(self) -> None:
        time.sleep(1)


class IntKeeper:
    def keep(self, value: int) -> None:
        time.sleep(1)


class NodeVisitor:
    def visit(self, node: Node) -> None:
        time.sleep(1)


class AnySender:
    def deliver(self, messages, timeout) -> None:
        time.sleep(1)


class FloatCounter:
    def add(self, n: float) -> None:
        time.sleep(1)


class IntFlag:
    def flag(self, on: int) -> None:
        time.sleep(1)


class SequenceLoader:
    def load(self, rows: Sequence[str]) -> None:
        time.sleep(1)


class StrictNominal(Explicit):
    def note(self, messages: dict) -> None:
        time.sleep(1)

    def mark(self) -> None:
        pass


class NodeEnterer:
    def enter(self, node: Node) -> None:
        time.sleep(1)


class StarFetcher:
    def fetch(self, *args) -> None:
        time.sleep(1)


class AnyTaker:
    def take(self, value: Any, limit: int) -> None:
        time.sleep(1)


class EitherHolder:
    def hold(self, value: int | str) -> None:
        time.sleep(1)


class StrWriter:
    def write(self, path: str) -> None:
        time.sleep(1)


class DictSorter:
    def order(self, rows: dict) -> None:
        time.sleep(1)


class ListBuilder:
    def build(self, source: Any, /) -> list[int]:
        time.sleep(1)
        return []


class FlagOpener:
    def open(self, *, flags: str) -> None:
        pass

    def close(self) -> None:
        time.sleep(1)


class ListStarter:
    def begin(self, *, state: list) -> None:
        pass

    def end(self) -> None:
        time.sleep(1)


class PlainEmitter:
    def emit(self, event: str) -> None:
        time.sleep(1)


class PositionalApplier:
    def apply(self, state: dict) -> None:
        time.sleep(1)


class LeafFactory:
    def make(self) -> Leaf:
        time.sleep(1)
        return Leaf()


class QuietRunner:
    def run_case(self, case: dict) -> None:
        time.sleep(1)


class TwoWaySaver:
    if FLAG:

        def save(self, state: dict) -> None:
            time.sleep(1)

    else:

        def save(self, state: list) -> None:
            time.sleep(1)
"#;

const SIGNATURES_CALLS: &str = r#"from pkg.protocols import (
    Applier,
    Builder,
    Client,
    Counter,
    Either,
    Emitter,
    Explicit,
    Factory,
    Fetcher,
    Flag,
    Job,
    Keyed,
    LeafVisitor,
    Loader,
    Loose,
    Opener,
    Plain,
    Runner,
    Saver,
    Sender,
    Sorter,
    Starter,
    Store,
    Task,
    Visitor,
    Writer,
)


async def send(sender: Sender) -> None:
    sender.send([], 1.0)


async def post(client: Client) -> None:
    client.post("/add", {})


async def put(store: Store) -> None:
    store.put("key")


async def stop(job: Job) -> None:
    job.stop()


async def cancel(task: Task) -> None:
    task.cancel()


async def keep(keyed: Keyed) -> None:
    keyed.keep(1)


async def visit(visitor: Visitor) -> None:
    visitor.visit(None)


async def plain(sender: Plain) -> None:
    sender.deliver([], 1.0)  # EFF101 [heuristic]


async def add(counter: Counter) -> None:
    counter.add(1)  # EFF101 [heuristic]


async def flag(flag: Flag) -> None:
    flag.flag(True)  # EFF101 [heuristic]


async def load(loader: Loader) -> None:
    loader.load([])  # EFF101 [heuristic]


async def note(nominal: Explicit) -> None:
    nominal.note([])  # EFF101 [heuristic]


async def enter(visitor: LeafVisitor, node) -> None:
    visitor.enter(node)  # EFF101 [heuristic]


async def fetch(fetcher: Fetcher) -> None:
    fetcher.fetch("/", 1)  # EFF101 [heuristic]


async def take(loose: Loose) -> None:
    loose.take([], 1)  # EFF101 [heuristic]


async def hold(either: Either) -> None:
    either.hold(1)  # EFF101 [heuristic]


async def write(writer: Writer, path) -> None:
    writer.write(path)  # EFF101 [heuristic]


async def order(sorter: Sorter, rows) -> None:
    sorter.order(rows)  # EFF101 [heuristic]


async def build(builder: Builder) -> None:
    builder.build({})


async def close(opener: Opener) -> None:
    opener.close()


async def end(starter: Starter) -> None:
    starter.end()


async def emit(emitter: Emitter) -> None:
    emitter.emit("start")


async def apply(applier: Applier) -> None:
    applier.apply(state={})  # EFF101 [heuristic]


async def make(factory: Factory) -> None:
    factory.make()  # EFF101 [heuristic]


async def run_case(runner: Runner) -> None:
    runner.run_case({})  # EFF101 [heuristic]


async def save(saver: Saver) -> None:
    saver.save({})  # EFF101 [heuristic]
"#;

/// A class with the member names of a protocol implements it only when each method it has for
/// one of the protocol's can take every call the protocol's method is declared to take: as
/// many positions, no more required ones, each keyword-only argument under its name, any
/// keyword where the protocol's method takes `**kwargs`, no keyword-only argument the
/// protocol's method does not require, and, where both declare a parameter's classes, every
/// class the protocol's method takes (`Sequence` is no `dict`, `object` no `dict`, a `str` no
/// `int`, an `object` no project class, a keyword-only `dict` no `list`). It also returns only
/// what the protocol's method is declared to return (a `list` is no `dict`). A class that does
/// not take it is no candidate of any call through the protocol, also of a member it does
/// take. What heki cannot tell keeps the candidate: no annotation, `Any`, `None`, an ABC or a
/// union that takes the class, a subclass or a numeric promotion, `*args`, a class outside the
/// project (`Path` for `str`), a project class with a base outside the project (`Ordered` for
/// `dict`), definitions of the method on two paths with other annotations, and a class naming
/// the protocol as a base. A required keyword-only argument binds a positional parameter of the
/// same name past the positions a call passes (`PositionalApplier`).
#[test]
fn a_class_implements_a_protocol_only_where_its_methods_take_the_protocols_calls() {
    check_marks_in(
        "protocol_signatures",
        SIGNATURES_CONFIG,
        &[
            ("pkg/nodes.py", SIGNATURES_NODES),
            ("pkg/protocols.py", SIGNATURES_PROTOCOLS),
            ("pkg/classes.py", SIGNATURES_CLASSES),
            ("pkg/calls.py", SIGNATURES_CALLS),
        ],
        &["EFF101"],
    );
}

const PROVIDER_AGENT: &str = r#"from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from typing import Protocol


class Provider(Protocol):
    def __call__(
        self,
        messages: Sequence[Mapping[str, object]],
        tools: Sequence[Mapping[str, object]],
    ) -> Mapping[str, object]: ...


@dataclass(frozen=True)
class Row:
    provider: Provider


class Prepared:
    def __init__(self, messages: list[dict[str, object]]) -> None:
        self.messages = messages


def call(
    row: Row,
    messages: Sequence[Mapping[str, object]],
    tools: Sequence[Mapping[str, object]],
) -> Mapping[str, object]:
    return row.provider(messages, tools)


def run(row: Row, prepared: Prepared | None) -> None:
    messages: list[dict[str, object]] = []
    request_messages: Sequence[Mapping[str, object]] = messages
    if prepared is not None:
        request_messages = prepared.messages
    call(row, request_messages, [])
"#;

const PROVIDER_HOST: &str = r#"from collections.abc import Mapping


class PlainHost:
    def __call__(self, body: dict, timeout: float) -> Mapping[str, object]:
        body.clear()
        body.update({"timeout": timeout})
        return {}
"#;

const RECONCILE: &str = r#"from typing import Protocol


class Reader(Protocol):
    def get(self, path: str) -> object: ...


class Client(Reader, Protocol):
    def post(self, path: str, payload: object) -> object: ...


def reconcile(client: Client, items: list[str]) -> None:
    for item in items:
        client.post("/api/add", {"item": item})
"#;

const OTHER_APP_SYNC: &str = r#"import json
import urllib.request
from typing import Any


class OtherClient:
    def get(self, path: str) -> Any:
        return self._call(path, None)

    def post(self, path: str, body: dict[str, Any]) -> Any:
        return self._call(path, json.dumps(body).encode())

    def _call(self, path: str, data: bytes | None) -> Any:
        with urllib.request.urlopen("http://other" + path, data) as response:
            return json.load(response)
"#;

/// A call through a protocol follows no class whose method cannot take what the protocol's
/// method is declared to take: `PlainHost.__call__` takes a `dict` and a `float` where a
/// `Provider` is called with two sequences, so no `MUT112` report of `run` comes from what it
/// changes; `OtherClient.post` takes a `dict` where a `Client`'s `post` takes any object, so no
/// `EFF102` report names it. The same classes declared to take what the protocols' methods take
/// are implementations, and the reports come back.
#[test]
fn a_call_through_a_protocol_follows_no_class_that_cannot_take_its_calls() {
    let rules = &["EFF102", "MUT112"];
    let p = Project::new("protocol_issue_shapes");
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT112\"]\n";
    p.write("pyproject.toml", config);
    p.write("pkg/__init__.py", "");
    p.write("pkg/agent.py", PROVIDER_AGENT);
    p.write("pkg/host.py", PROVIDER_HOST);
    p.write("reconciler/reconcile.py", RECONCILE);
    p.write("other_app/sync.py", OTHER_APP_SYNC);
    assert_eq!(reported(&p, rules), Vec::new());
    p.write(
        "pkg/host.py",
        &PROVIDER_HOST.replace("body: dict, timeout: float", "body, timeout"),
    );
    p.write(
        "other_app/sync.py",
        &OTHER_APP_SYNC.replace("body: dict[str, Any]", "body: object"),
    );
    let at = |path: &str, line: u64, rule: &str| (path.to_owned(), line, rule.to_owned());
    assert_eq!(
        reported(&p, rules),
        vec![
            at("pkg/agent.py", 37, "MUT112"),
            at("reconciler/reconcile.py", 14, "EFF102"),
        ]
    );
}

const SESSION_LOOP: &str = r#"from typing import Protocol


class Workspace:
    pass


class SessionRunner(Protocol):
    def __call__(
        self,
        persona: str,
        scenario: str,
        harness: object,
        *,
        workspace_dir: Workspace | None = None,
    ) -> object: ...


class Orchestrator:
    def __init__(self, run_session: SessionRunner) -> None:
        self._run_session = run_session

    def run_round(self, sessions: list[tuple[str, str]]) -> None:
        for persona, scenario in sessions:
            self._run_session(persona, scenario, None, workspace_dir=Workspace())
"#;

const TRIAL_EXECUTOR: &str = r#"from openai import OpenAI


class TrialExecutor:
    def __call__(self, trial, attempt, attempt_root):
        with OpenAI(api_key="key") as client:
            return client.models.list()
"#;

/// A class whose method has no parameter for a keyword-only argument the protocol's method
/// declares is no implementation, also where the protocol's method returns `object`:
/// `TrialExecutor.__call__` raises `TypeError` on the `workspace_dir=` every call through a
/// `SessionRunner` passes, so the client it builds is no `EFF102` report of the loop. The same
/// class taking the keyword, or any keyword through `**options`, implements the protocol, and the
/// report comes back.
#[test]
fn a_class_without_a_keyword_the_protocols_method_takes_is_no_implementation() {
    let rules = &["EFF102"];
    let p = Project::new("protocol_keyword_only");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    p.write("loop/__init__.py", "");
    p.write("loop/orchestrator.py", SESSION_LOOP);
    p.write("evaluation/__init__.py", "");
    p.write("evaluation/executor.py", TRIAL_EXECUTOR);
    assert_eq!(reported(&p, rules), Vec::new());
    let in_loop = vec![("loop/orchestrator.py".to_owned(), 25, "EFF102".to_owned())];
    for params in [
        "attempt_root, *, workspace_dir=None):",
        "attempt_root, **options):",
    ] {
        let executor = TRIAL_EXECUTOR.replace("attempt_root):", params);
        p.write("evaluation/executor.py", &executor);
        assert_eq!(reported(&p, rules), in_loop, "{params}");
    }
}

#[test]
fn a_call_keeps_the_candidates_heki_cannot_judge_by_its_arguments() {
    check_marks_in(
        "call_candidates_kept",
        CANDIDATES_CONFIG,
        &[("pkg/candidates.py", CANDIDATES), ("pkg/kept.py", KEPT)],
        &["EFF201"],
    );
}

/// A method named like a container mutator changes its receiver in place only when the
/// receiver's class does not define it: a project method's own summary decides.
const HOLDERS: &str = r#"class Stats:
    def clear(self):
        return None


class Tally(list):
    pass


class Counter:
    def __init__(self):
        self.seen = []

    def clear(self):
        self.seen.clear()


class Holder:
    def __init__(self):
        self.stats = Stats()
        self.tally = Tally()
        self.counter = Counter()


def reset(h: Holder):
    h.stats.clear()
    h.tally.clear()  # MUT201
    h.counter.clear()
"#;

#[test]
fn a_project_method_named_like_a_container_mutator_decides_itself() {
    check_marks(
        "named_mutators",
        &[("pkg/holders.py", HOLDERS)],
        &["MUT201"],
    );
}

/// An augmented assignment changes a built-in container in place (`items += ys` extends the list
/// a local name holds); on a copy or an immutable value it binds a new object.
const AUGMENTED: &str = r#"from pkg.model import Model


def extend_alias(m: Model):
    items = m.items
    items += [1]  # MUT201


def through_attribute(m: Model):
    m.items += [1]  # MUT201


def copied(m: Model):
    items = list(m.items)
    items += [1]


def counted(m: Model):
    n = len(m.items)
    n += 1
    return n
"#;

#[test]
fn augmented_assignments_change_containers_in_place() {
    check_marks(
        "augmented_assignments",
        &[("pkg/model.py", MODEL), ("pkg/augmented.py", AUGMENTED)],
        &["MUT201"],
    );
}

/// A mixin's method calling a method on its own `self` runs the implementation of the class
/// the receiver is: on a receiver of known class, only the implementations of classes related to
/// it count (an async client sharing the mixin with a sync one runs the async one).
const MIXINS: &str = r#"import time


class Commands:
    def masters(self):
        return self.execute_command("MASTERS")

    def relay(self):
        return self.masters()


class SyncClient(Commands):
    def execute_command(self, *args):
        time.sleep(1)


class SyncPipeline(SyncClient):
    pass


class AsyncClient(Commands):
    async def execute_command(self, *args):
        return args


class AsyncCommands(Commands):
    async def amasters(self):
        return self.masters()


async def on_async(c: AsyncClient):
    await c.masters()
    await c.relay()


async def on_sync(c: SyncClient):
    c.masters()  # EFF101 [heuristic]
    c.relay()  # EFF101 [heuristic]


async def on_sync_subclass(c: SyncPipeline):
    c.masters()  # EFF101 [heuristic]


async def on_any(c: Commands):
    c.masters()  # EFF101 [heuristic]


class Sentinel:
    def __init__(self):
        self.clients = [AsyncClient()]

    async def each(self):
        for c in self.clients:
            await c.masters()
"#;

#[test]
fn a_mixin_method_runs_the_implementations_of_its_receivers_class() {
    check_marks("mixins", &[("pkg/mixins.py", MIXINS)], &["EFF101"]);
}

/// An effect a method reaches through a subclass's implementation on its own `self` and also
/// through a plain call runs whatever `self` is; of two chains through one implementation, the
/// shorter one is kept.
const HOOKS: &str = r#"import time


def pause():
    time.sleep(1)


class Base:
    def run(self):
        self.flush()
        pause()

    def run_short_first(self):
        self.flush()
        self.slow_path()

    def run_long_first(self):
        self.slow_path()
        self.flush()

    def slow_path(self):
        self.flush()


class FileSink(Base):
    def flush(self):
        time.sleep(1)


class Quiet(Base):
    def flush(self):
        pass


async def on_quiet(q: Quiet):
    q.run()  # EFF101
    q.run_short_first()
    q.run_long_first()


async def on_file(f: FileSink):
    f.run_short_first()  # EFF101 [heuristic]
    f.run_long_first()  # EFF101 [heuristic]
"#;

#[test]
fn an_effect_through_self_and_a_plain_call_runs_for_every_receiver() {
    check_marks("self_hooks", &[("pkg/hooks.py", HOOKS)], &["EFF101"]);
    let p = Project::new("self_hooks_chains");
    p.write("pkg/__init__.py", "").write("pkg/hooks.py", HOOKS);
    let (_, stdout, _) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    // `(line of the report, line of the hop into `FileSink.flush`)`.
    let hops: Vec<(u64, u64)> = diags
        .iter()
        .filter(|d| d["qualname"] == "on_file")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["related"][1]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(hops, [(42, 14), (43, 19)], "{diags:#?}");
}

/// An object of a class deriving from both of two classes that implement the call a helper makes
/// on `self` may run either implementation, so the helper's effect reaches it by both chains.
/// The report shows the shorter one.
const TWO_PROVIDERS: &str = r#"import time


class Pipeline:
    def run(self):
        return self.step()

    def step(self):
        return 1


class Behind(Pipeline):
    def step(self):
        return self.wait()

    def wait(self):
        time.sleep(1)


class Direct(Pipeline):
    def step(self):
        time.sleep(1)


class Both(Direct, Behind):
    pass


async def on_both():
    Both().run()  # EFF101 [heuristic]
"#;

#[test]
fn an_object_of_a_class_deriving_from_two_providers_reaches_the_shorter_chain() {
    check_marks(
        "two_providers",
        &[("pkg/steps.py", TWO_PROVIDERS)],
        &["EFF101"],
    );
    let p = Project::new("two_providers_chains");
    p.write("pkg/__init__.py", "")
        .write("pkg/steps.py", TWO_PROVIDERS);
    let (_, stdout, _) = p.check(&["--select", "EFF101", "--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    // `(line, call)` of each hop: `Pipeline.run` calls `Direct.step`, which calls `time.sleep`.
    let hops: Vec<(u64, &str)> = diags[0]["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["line"].as_u64().unwrap(), r["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        hops,
        [
            (30, "`on_both` calls `pkg.steps.Pipeline.run`"),
            (6, "`Pipeline.run` calls `pkg.steps.Direct.step`"),
            (22, "`Direct.step` calls `time.sleep`"),
        ],
        "{diags:#?}"
    );
}

/// A helper calling a method on its parameter runs a subclass's override only when the argument
/// may be an instance of the subclass: an object the caller constructs by calling the class by
/// name (directly, through a copy, through its module) is exactly that class, and so is the
/// object such a construction hands its `__init__`; calling it or reading its property runs its
/// class's implementations alone. A parameter, `cls(...)`, a factory's result, or an instance of
/// the subclass may be one. The helpers handing the parameter on keep the question for their
/// callers (`EffectSummary::provided`), also where one subclass's override reaches
/// another's on what it is handed (`Rack.put` on a factory's result).
const EXACT_CORE: &str = r#"class Notes:
    def __init__(self):
        self.setup()

    def setup(self):
        pass

    def preview(self):
        return 1

    def run(self):
        return self.preview()

    def __call__(self):
        return 1

    @property
    def size(self):
        return 1


def prepare(notes: Notes):
    return notes.preview()


def make() -> Notes:
    return Notes()


class Shelf:
    def put(self, notes: Notes):
        return 1


def store(shelf: Shelf):
    return shelf.put(make())


def hand_on(notes: Notes):
    return prepare(notes)


async def concrete():
    prepare(Notes())


async def from_argument(notes: Notes):
    prepare(notes)  # EFF101 [heuristic]


async def direct():
    Notes().preview()


async def copied():
    n = Notes()
    n.run()


async def handed_on():
    hand_on(Notes())


async def handed_on_open(notes: Notes):
    hand_on(notes)  # EFF101 [heuristic]


async def constructed():
    return Notes()


async def called():
    Notes()()


async def sized():
    return Notes().size


async def made():
    prepare(make())  # EFF101 [heuristic]


async def stored(shelf: Shelf):
    store(shelf)  # EFF101 [heuristic]


async def stored_exact():
    store(Shelf())


class Maker:
    @classmethod
    async def make(cls):
        prepare(cls())  # EFF101 [heuristic]
"#;

const EXACT_GATE: &str = r#"import time

from pkg import core
from pkg.core import Notes, prepare


class Gate(Notes):
    def setup(self):
        time.sleep(1)

    def preview(self):
        time.sleep(1)

    def __call__(self):
        time.sleep(1)

    @property
    def size(self):
        time.sleep(1)
        return 1


class Rack(core.Shelf):
    def put(self, notes: Notes):
        return notes.preview()


async def subclass():
    g = Gate()  # EFF101 [heuristic]
    prepare(g)  # EFF101 [heuristic]


class Child(Gate):
    pass


async def inherited():
    c = Child()  # EFF101 [heuristic]
    prepare(c)  # EFF101 [heuristic]


async def through_module():
    core.prepare(core.Notes())


async def named_through_module():
    made = core.Notes
    prepare(made())
"#;

/// A class with a `__new__` of its own, or a custom metaclass whose `__call__` returns another
/// class's instance, may hand out an instance of another class, and a class name the project
/// binds to another class may construct that one: none of these constructions is exactly the
/// class.
const NOT_EXACT: &str = r#"import time


class Plain:
    def run(self):
        return 1


class Slow(Plain):
    def run(self):
        time.sleep(1)


class Pooled(Plain):
    def __new__(cls):
        return object.__new__(Slow)


class Meta(type):
    def __call__(cls, *args):
        return object.__new__(Slower)


class Based(metaclass=Meta):
    def run(self):
        return 1


class Slower(Based):
    def run(self):
        time.sleep(1)


def call(p: Plain):
    return p.run()


def helper(b: Based):
    return b.run()


async def made():
    call(Plain())  # EFF101 [heuristic]


async def pooled():
    call(Pooled())  # EFF101 [heuristic]


async def metaclass():
    helper(Based())  # EFF101 [heuristic]


def patch():
    global Plain
    Plain = Slow
"#;

#[test]
fn an_exact_instance_runs_only_its_classs_implementations() {
    check_marks(
        "exact_instances",
        &[("pkg/core.py", EXACT_CORE), ("pkg/gate.py", EXACT_GATE)],
        &["EFF101"],
    );
    check_marks("not_exact", &[("pkg/plain.py", NOT_EXACT)], &["EFF101"]);
}

/// A subclass's override of a call on one parameter (`Rack.put` on `tray`) reaching the override
/// another subclass gives a call on a second parameter (`Gate.preview` on `card`) runs only when
/// both arguments may be instances of their subclasses: an exact `Tray` or an exact `Card` runs
/// neither. A subclass inheriting the override (`Child` of `Gate`) runs it, also called on an
/// exact instance, which reaches it surely.
const FORWARD_CORE: &str = r#"class Card:
    def preview(self):
        return 1


class Tray:
    def put(self, card: Card):
        return 1


def forward(tray: Tray, card: Card):
    return tray.put(card)


def forward_on(tray: Tray, card: Card):
    return forward(tray, card)
"#;

const FORWARD_SUB: &str = r#"import time

from pkg.core import Card, Tray, forward, forward_on


class Gate(Card):
    def preview(self):
        time.sleep(1)


class Child(Gate):
    pass


class Rack(Tray):
    def put(self, card: Card):
        return card.preview()


async def exact_tray():
    forward(Tray(), Gate())


async def exact_card():
    forward(Rack(), Card())


async def both():
    forward(Rack(), Gate())  # EFF101 [heuristic]


async def inherited():
    forward(Rack(), Child())  # EFF101 [heuristic]


async def inherited_direct():
    Child().preview()  # EFF101


async def open_tray(tray: Tray):
    forward(tray, Gate())  # EFF101 [heuristic]


async def open_tray_exact_card(tray: Tray):
    forward_on(tray, Card())


async def open_card(card: Card):
    forward_on(Rack(), card)  # EFF101 [heuristic]


async def open_both(tray: Tray, card: Card):
    forward_on(tray, card)  # EFF101 [heuristic]
"#;

/// A class name that a module on the way binds again may hold another class when it is called:
/// `global Base; Base = Sub` in a function of the module reading it or of a module it is read
/// through, or a star import of the reading module, which may bind any name it reads. Calling it
/// makes no exact instance. A name nothing binds again does.
const REBOUND_MODEL: &str = r#"import time


class Base:
    def run(self):
        return 1


class Sub(Base):
    def run(self):
        time.sleep(1)


def call(b: Base):
    return b.run()
"#;

const REBOUND_GLOBAL: &str = r#"from pkg.model import Base, Sub, call


def use_sub():
    global Base
    Base = Sub


async def caller():
    call(Base())  # EFF101 [heuristic]
"#;

const REBOUND_EXPORTS: &str = "from pkg.model import Sub as Base\n";

const REBOUND_STARRED: &str = r#"from pkg.model import Base, call
from pkg.exports import *


async def caller():
    call(Base())  # EFF101 [heuristic]
"#;

const REBOUND_HUB: &str = r#"from pkg.model import Base, Sub, call


def use_sub():
    global Base
    Base = Sub
"#;

const REBOUND_VIA_HUB: &str = r#"from pkg import hub


async def caller():
    hub.call(hub.Base())  # EFF101 [heuristic]
"#;

const REBOUND_FIXED: &str = r#"from pkg import model
from pkg.model import Base, call


async def caller():
    call(Base())


async def through_module():
    model.call(model.Base())
"#;

/// A `__new__` bound on a class after its body, by a store on the class object or by an
/// `__init_subclass__` storing on the classes it is handed, or bound in the body by an
/// assignment, may return an instance of another class: calling the class makes no exact
/// instance.
const NEW_MODEL: &str = r#"import time


class Base:
    def run(self):
        return 1


class Sub(Base):
    def run(self):
        time.sleep(1)


def call(b: Base):
    return b.run()


def make_sub(cls):
    return object.__new__(Sub)


class Assigned(Base):
    __new__ = staticmethod(make_sub)


async def assigned():
    call(Assigned())  # EFF101 [heuristic]
"#;

const NEW_STORED_USE: &str = r#"from pkg.model import Base, call


async def made():
    call(Base())  # EFF101 [heuristic]
"#;

const NEW_STORED: &str = r#"from pkg.model import Base, make_sub

Base.__new__ = staticmethod(make_sub)
"#;

const NEW_HOOK: &str = r#"from pkg.model import make_sub


class Hooked:
    def __init_subclass__(cls, **kwargs):
        super().__init_subclass__(**kwargs)
        cls.__new__ = staticmethod(make_sub)
"#;

/// The store of `Hooked.__init_subclass__` lands on its subclasses alone: `Base()` is a `Base`.
const NEW_HOOK_USE: &str = r#"from pkg.hook import Hooked
from pkg.model import Base, call


class Child(Hooked, Base):
    pass


async def made():
    call(Base())


async def hooked():
    call(Child())  # EFF101 [heuristic]
"#;

/// Python looks `__new__` up along the MRO of the class it calls, so a `__new__` stored after a
/// class body reaches the classes its receiver may be and their subclasses alone
/// ([`heki_effect::ProjectDecls::new_stored_along`]). Each store below goes with [`new_scope_use`].
const NEW_SCOPE_MODEL: &str = r#"import time


class Plain:
    def run(self):
        time.sleep(1)


class Target:
    def run(self):
        time.sleep(1)


class TargetSub(Target):
    pass


class Starts:
    def __init__(self):
        time.sleep(1)


class Local:
    def run(self):
        pass


def other_new(cls, *args, **kwargs):
    return Local()
"#;

/// A row of [`a_new_stored_after_a_body_reaches_the_classes_its_receiver_may_be`]: its name, the
/// files storing `__new__`, and the marked use with the certainty of the report on `Path(p)`.
type NewScopeRow<'r> = (&'r str, &'r [(&'r str, &'r str)], &'r (String, &'r str));

/// The constructions a store may reach, with the marks of the classes no store names and of
/// `Target` and its subclass. `Path(p)` is reported either way, of the certainty the row names.
fn new_scope_use(plain: &str, target: &str) -> String {
    format!(
        r#"from pathlib import Path

from pkg.model import Plain, Starts, Target, TargetSub


async def direct(p: str):
    return Path(p).exists()  # EFF105


async def plain():
    Plain().run()  # EFF101{plain}


async def starts():
    Starts()  # EFF101{plain}


async def target():
    Target().run()  # EFF101{target}


async def target_sub():
    TargetSub().run()  # EFF101{target}
"#
    )
}

/// `Target.__new__` bound by name, by a loop over the names of special methods, by a helper the
/// project hands `Target`, and by a helper no project code calls (only a test calls it).
const NEW_SCOPE_ON_TARGET: &str = r#"from pkg.model import Target, other_new

Target.__new__ = staticmethod(other_new)
"#;

const NEW_SCOPE_ONE_OF_NAMES: &str = r#"from pkg.model import Target, other_new

for name in ("__new__", "__copy__"):
    setattr(Target, name, staticmethod(other_new))
"#;

const NEW_SCOPE_HANDED: &str = r#"from pkg.model import Target, other_new


def install(cls):
    cls.__new__ = staticmethod(other_new)


install(Target)
"#;

/// A helper handed an object a name outside the project holds, which is no class heki knows, and
/// one handed a class of the standard library (one the catalog lists, or only its types know) or
/// of the catalog.
const NEW_SCOPE_HANDED_LIBRARY_NAME: &str = r#"from flask import g

from pkg.model import Target, other_new


def offline(obj):
    type(obj).__new__ = staticmethod(other_new)


def load():
    g.job = Target()
    offline(g.job)
"#;

const NEW_SCOPE_HANDED_STDLIB: &str = r#"import pathlib

from pkg.model import other_new


def install(cls):
    cls.__new__ = staticmethod(other_new)


install(pathlib.Path)
"#;

const NEW_SCOPE_HANDED_STDLIB_TYPES: &str = r#"import textwrap

from pkg.model import other_new


def install(cls):
    cls.__new__ = staticmethod(other_new)


install(textwrap.TextWrapper)
"#;

const NEW_SCOPE_HANDED_CATALOG: &str = r#"import requests

from pkg.model import other_new


def install(cls):
    cls.__new__ = staticmethod(other_new)


install(requests.Session)
"#;

const NEW_SCOPE_UNUSED: &str = r#"from pkg.model import other_new


def add_type_dispatch(model_cls):
    model_cls.__new__ = staticmethod(other_new)
    return model_cls
"#;

const NEW_SCOPE_TEST_CALL: &str = r#"from pkg.model import Target
from pkg.store import add_type_dispatch


def test_dispatch():
    add_type_dispatch(Target)
"#;

/// A closure reading the package from its function's scope: for a member, calling the helper
/// with `Target`, and handing the package on, which may call the helper with any class.
const NEW_SCOPE_CLOSURE_MEMBER: &str = r#"def run(items):
    import pkg.store

    def key(item):
        return pkg.store.__name__

    return sorted(items, key=key)
"#;

const NEW_SCOPE_CLOSURE_CALL: &str = r#"def run():
    import pkg.store
    from pkg.model import Target

    def go():
        pkg.store.add_type_dispatch(Target)

    return go
"#;

const NEW_SCOPE_CLOSURE_HANDED: &str = r#"def run(register):
    import pkg.store

    def go():
        register(pkg)

    return go
"#;

/// A cell bound once holds that value wherever the closure reads it, also when the import comes
/// after the `def`; one a nested scope binds again (`nonlocal`) may hold another class.
const NEW_SCOPE_CLOSURE_LATE: &str = r#"def run():
    from pkg.model import Target

    def go():
        hooks.add_type_dispatch(Target)

    import pkg.store as hooks

    return go
"#;

/// A cell read in a branch, a nested scope's `nonlocal` binding a parameter of its own of the
/// same name, and a comprehension's iteration variable of the name leave the cell the one class
/// bound; a lambda in a comprehension reading the iteration variable may read any class.
const NEW_SCOPE_CLOSURE_OWN_CELLS: &str = r#"from pkg.model import Target
from pkg.store import add_type_dispatch


def run(debug, other, rows):
    chosen = Target
    if debug:
        print(chosen)

    def go():
        add_type_dispatch(chosen)

    def session(chosen):
        def swap(new):
            nonlocal chosen
            chosen = new

        return swap

    counts = {chosen: sum(isinstance(row, chosen) for row in rows) for chosen in (int, str)}
    go()
    return session(other), counts
"#;

const NEW_SCOPE_CLOSURE_COMPREHENSION: &str = r#"from pkg.model import Plain
from pkg.store import add_type_dispatch


def run(classes):
    chosen = Plain

    def fallback():
        add_type_dispatch(chosen)

    return [lambda: add_type_dispatch(chosen) for chosen in classes] or [fallback]
"#;

/// A cell bound after the `def` beside a comprehension's captured iteration variable of the name:
/// the closure may read either.
const NEW_SCOPE_CLOSURE_LATE_COMPREHENSION: &str = r#"from pkg.model import Plain
from pkg.store import add_type_dispatch


def run(classes, rows):
    def go():
        add_type_dispatch(chosen)

    chosen = Plain
    counts = {chosen: sum(isinstance(row, chosen) for row in rows) for chosen in classes}
    go()
    return counts
"#;

const NEW_SCOPE_CLOSURE_REBOUND: &str = r#"from pkg.model import Plain
from pkg.store import add_type_dispatch


def run(other):
    chosen = Plain

    def go():
        add_type_dispatch(chosen)

    def pick():
        nonlocal chosen
        chosen = other

    pick()
    go()
"#;

/// Receivers that may be any class: a helper handed a loop variable, a nested helper, a class
/// whose name a decorator binds to another class, and `type(self)` or `self.__class__` in a
/// method another class may borrow.
const NEW_SCOPE_LOOP: &str = r#"from pkg.model import other_new


def install(cls):
    cls.__new__ = staticmethod(other_new)


def setup(classes):
    for c in classes:
        install(c)
"#;

const NEW_SCOPE_NESTED: &str = r#"from pkg.model import Target, other_new


def outer(other):
    def install(cls):
        cls.__new__ = staticmethod(other_new)

    install(Target)
    install(other)
"#;

const NEW_SCOPE_REPLACED: &str = r#"from pkg.model import Plain, other_new


def replace(cls):
    return Plain


@replace
class Alias:
    pass


Alias.__new__ = staticmethod(other_new)
"#;

const NEW_SCOPE_OWN_CLASS: &str = r#"from pkg.model import other_new


class Mixin:
    def patch(self):
        type(self).__new__ = staticmethod(other_new)
"#;

const NEW_SCOPE_OWN_CLASS_READ: &str = r#"from pkg.model import other_new


class Mixin:
    def patch(self):
        self.__class__.__new__ = staticmethod(other_new)
"#;

/// Names outside the project: a third-party class and its project subclass, a standard library
/// class, and a builtin class, which rejects the store.
const NEW_SCOPE_THIRD_PARTY: &str = r#"import time

import zeroconf

from pkg.model import other_new

zeroconf.Zeroconf.__new__ = other_new


class Shared(zeroconf.Zeroconf):
    def run(self):
        time.sleep(1)


async def shared():
    Shared().run()  # EFF101 [heuristic]
"#;

const NEW_SCOPE_STDLIB: &str = r#"import pathlib

from pkg.model import other_new

pathlib.Path.__new__ = other_new
"#;

const NEW_SCOPE_BUILTIN: &str = r#"from pkg.model import other_new

int.__new__ = other_new
"#;

/// Calling a class runs its metaclass's `__call__`, and `type.__call__` the `__new__` the class
/// holds: a metaclass whose method stores `__new__` on the class it runs on, and one whose
/// `__call__`, or the next one it may call, is bound after the class body, may give an object
/// of another class. A metaclass that registers its classes, that stores another name on them,
/// whose `__call__` passes the call on or keeps one instance, or whose own `__call__` ends the
/// call before the one bound again, also where a base names the metaclass bound again, gives an
/// instance of the class.
const METACLASS_CONSTRUCTS: &str = r#"import time

REGISTRY = {}


class Local:
    def run(self):
        pass


def other(cls, *args, **kwargs):
    return Local()


class Waits:
    def run(self):
        time.sleep(1)


class Swaps(type):
    def __init__(cls, name, bases, ns):
        super().__init__(name, bases, ns)
        cls.__new__ = staticmethod(other)


class Swapped(Waits, metaclass=Swaps):
    pass


class SwappedChild(Swapped):
    pass


class SwapsToo(Swaps):
    pass


class SwappedToo(Waits, metaclass=SwapsToo):
    pass


class SwapsMade(type):
    def __new__(mcls, name, bases, ns):
        made = super().__new__(mcls, name, bases, ns)
        made.__new__ = staticmethod(other)
        return made


class SwappedMade(Waits, metaclass=SwapsMade):
    pass


class SwapsLater(type):
    def swap(cls):
        setattr(cls, "__new__", staticmethod(other))


class SwappedLater(Waits, metaclass=SwapsLater):
    pass


SwappedLater.swap()


class Root(type):
    pass


class PassesOn(Root):
    def __call__(cls, *args, **kwargs):
        return super().__call__(*args, **kwargs)


class Ends(Root):
    def __call__(cls, *args, **kwargs):
        return type.__call__(cls, *args, **kwargs)


class KeepsNext(Root):
    kept = {}

    def __call__(cls, *args, **kwargs):
        if cls not in cls.kept:
            cls.kept[cls] = super().__call__(*args, **kwargs)
        return cls.kept[cls]


class Replaced(Waits, metaclass=Root):
    pass


class KeptNext(Waits, metaclass=KeepsNext):
    pass


class EndsBeforeItsBases(Replaced, metaclass=Ends):
    pass


class ReplacedNext(Waits, metaclass=PassesOn):
    pass


class EndsBefore(Waits, metaclass=Ends):
    pass


Root.__call__ = other


class Registers(type):
    def __init__(cls, name, bases, ns):
        super().__init__(name, bases, ns)
        cls.label = name.lower()
        REGISTRY[name] = cls


class Registered(Waits, metaclass=Registers):
    pass


class Delegates(type):
    def __call__(cls, *args, **kwargs):
        made = super().__call__(*args, **kwargs)
        return made


class Delegated(Waits, metaclass=Delegates):
    pass


class KeepsOne(type):
    kept = {}

    def __call__(cls, *args, **kwargs):
        if cls not in cls.kept:
            cls.kept[cls] = super().__call__(*args, **kwargs)
        return cls.kept[cls]


class Single(Waits, metaclass=KeepsOne):
    pass


async def new_stored():
    Swapped().run()  # EFF101 [heuristic]
    SwappedChild().run()  # EFF101 [heuristic]
    SwappedToo().run()  # EFF101 [heuristic]
    SwappedMade().run()  # EFF101 [heuristic]
    SwappedLater().run()  # EFF101 [heuristic]


async def call_replaced():
    Replaced().run()  # EFF101 [heuristic]
    ReplacedNext().run()  # EFF101 [heuristic]
    KeptNext().run()  # EFF101 [heuristic]


async def ends_before():
    EndsBefore().run()  # EFF101


async def ends_before_its_bases():
    EndsBeforeItsBases().run()  # EFF101


async def registered():
    Registered().run()  # EFF101


async def delegated():
    Delegated().run()  # EFF101


async def single():
    Single().run()  # EFF101
"#;

#[test]
fn a_metaclass_storing_new_or_replaced_call_makes_no_exact_instance() {
    check_marks(
        "metaclass_constructs",
        &[("pkg/app.py", METACLASS_CONSTRUCTS)],
        &["EFF101"],
    );
}

#[test]
fn an_override_on_one_parameter_reaching_one_on_another_needs_both() {
    check_marks(
        "exact_forwarded",
        &[("pkg/core.py", FORWARD_CORE), ("pkg/sub.py", FORWARD_SUB)],
        &["EFF101"],
    );
}

#[test]
fn a_class_name_bound_again_makes_no_exact_instance() {
    let model = ("pkg/model.py", REBOUND_MODEL);
    check_marks(
        "exact_rebound_global",
        &[model, ("pkg/app.py", REBOUND_GLOBAL)],
        &["EFF101"],
    );
    check_marks(
        "exact_rebound_star",
        &[
            model,
            ("pkg/exports.py", REBOUND_EXPORTS),
            ("pkg/starred.py", REBOUND_STARRED),
        ],
        &["EFF101"],
    );
    check_marks(
        "exact_rebound_on_the_way",
        &[
            model,
            ("pkg/hub.py", REBOUND_HUB),
            ("pkg/via_hub.py", REBOUND_VIA_HUB),
        ],
        &["EFF101"],
    );
    check_marks(
        "exact_rebound_fixed",
        &[model, ("pkg/fixed.py", REBOUND_FIXED)],
        &["EFF101"],
    );
}

#[test]
fn a_new_bound_on_a_class_makes_no_exact_instance() {
    let model = ("pkg/model.py", NEW_MODEL);
    let used = ("pkg/use.py", NEW_STORED_USE);
    check_marks(
        "exact_new_stored",
        &[model, used, ("pkg/stored.py", NEW_STORED)],
        &["EFF101"],
    );
    check_marks(
        "exact_new_hook",
        &[
            model,
            ("pkg/use.py", NEW_HOOK_USE),
            ("pkg/hook.py", NEW_HOOK),
        ],
        &["EFF101"],
    );
}

#[test]
fn a_new_stored_after_a_body_reaches_the_classes_its_receiver_may_be() {
    let model = ("pkg/model.py", NEW_SCOPE_MODEL);
    let tied = (new_scope_use("", " [heuristic]"), "exact");
    let none = (new_scope_use("", ""), "exact");
    let any = (new_scope_use(" [heuristic]", " [heuristic]"), "heuristic");
    let stdlib = (new_scope_use("", ""), "heuristic");
    let rows: &[NewScopeRow] = &[
        (
            "new_scope_on_target",
            &[("pkg/store.py", NEW_SCOPE_ON_TARGET)],
            &tied,
        ),
        (
            "new_scope_one_of_names",
            &[("pkg/store.py", NEW_SCOPE_ONE_OF_NAMES)],
            &tied,
        ),
        (
            "new_scope_handed",
            &[("pkg/store.py", NEW_SCOPE_HANDED)],
            &tied,
        ),
        (
            "new_scope_handed_library_name",
            &[("pkg/store.py", NEW_SCOPE_HANDED_LIBRARY_NAME)],
            &any,
        ),
        (
            "new_scope_handed_stdlib",
            &[("pkg/store.py", NEW_SCOPE_HANDED_STDLIB)],
            &stdlib,
        ),
        (
            "new_scope_handed_stdlib_types",
            &[("pkg/store.py", NEW_SCOPE_HANDED_STDLIB_TYPES)],
            &stdlib,
        ),
        (
            "new_scope_handed_catalog",
            &[("pkg/store.py", NEW_SCOPE_HANDED_CATALOG)],
            &none,
        ),
        (
            "new_scope_unused",
            &[("pkg/store.py", NEW_SCOPE_UNUSED)],
            &none,
        ),
        (
            "new_scope_test_call",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("tests/__init__.py", ""),
                ("tests/test_store.py", NEW_SCOPE_TEST_CALL),
            ],
            &none,
        ),
        (
            "new_scope_closure_member",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_MEMBER),
            ],
            &none,
        ),
        (
            "new_scope_closure_call",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_CALL),
            ],
            &tied,
        ),
        (
            "new_scope_closure_handed",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_HANDED),
            ],
            &any,
        ),
        (
            "new_scope_closure_late",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_LATE),
            ],
            &tied,
        ),
        (
            "new_scope_closure_rebound",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_REBOUND),
            ],
            &any,
        ),
        (
            "new_scope_closure_own_cells",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_OWN_CELLS),
            ],
            &tied,
        ),
        (
            "new_scope_closure_comprehension",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_COMPREHENSION),
            ],
            &any,
        ),
        (
            "new_scope_closure_late_comprehension",
            &[
                ("pkg/store.py", NEW_SCOPE_UNUSED),
                ("pkg/cli.py", NEW_SCOPE_CLOSURE_LATE_COMPREHENSION),
            ],
            &any,
        ),
        ("new_scope_loop", &[("pkg/store.py", NEW_SCOPE_LOOP)], &any),
        (
            "new_scope_nested",
            &[("pkg/store.py", NEW_SCOPE_NESTED)],
            &any,
        ),
        (
            "new_scope_replaced",
            &[("pkg/store.py", NEW_SCOPE_REPLACED)],
            &any,
        ),
        (
            "new_scope_own_class",
            &[("pkg/store.py", NEW_SCOPE_OWN_CLASS)],
            &any,
        ),
        (
            "new_scope_own_class_read",
            &[("pkg/store.py", NEW_SCOPE_OWN_CLASS_READ)],
            &any,
        ),
        (
            "new_scope_third_party",
            &[("pkg/store.py", NEW_SCOPE_THIRD_PARTY)],
            &none,
        ),
        (
            "new_scope_stdlib",
            &[("pkg/store.py", NEW_SCOPE_STDLIB)],
            &stdlib,
        ),
        (
            "new_scope_builtin",
            &[("pkg/store.py", NEW_SCOPE_BUILTIN)],
            &none,
        ),
    ];
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n";
    for (name, stores, (used, path)) in rows {
        let mut files = vec![model, ("pkg/use.py", used.as_str())];
        files.extend_from_slice(stores);
        let p = check_marks_in(name, config, &files, &["EFF101", "EFF105"]);
        let (_, stdout, _) = p.check(&["--output-format", "json"]);
        let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
        let certainty = (diags.iter())
            .find(|d| d["rule_code"] == "EFF105" && d["path"] == "pkg/use.py")
            .map(|d| d["certainty"].as_str().unwrap());
        assert_eq!(certainty, Some(*path), "{name}");
    }
}

/// A class whose bases C3 cannot linearize keeps the depth-first, left-to-right order: a base
/// order its subclass contradicts (Python rejects the class statement, as the test expects),
/// and bases that name the class itself (a class extending an imported class of its own name
/// with a mixin).
const UNORDERED: &str = r#"import time

import pytest

from pkg.parsers import Parser


class Mixin:
    def extra(self):
        time.sleep(1)


class Parser(Parser, Mixin):
    pass


async def on_parser(p: Parser):
    p.extra()  # EFF101


class X:
    def read(self):
        time.sleep(1)


class Y:
    def read(self):
        pass


class A(X, Y):
    pass


class B(Y, X):
    pass


def rejects_an_inconsistent_order():
    with pytest.raises(TypeError):

        class Both(A, B):
            async def run(self):
                self.read()  # EFF101
"#;

#[test]
fn bases_c3_cannot_linearize_keep_the_depth_first_order() {
    check_marks(
        "unordered_bases",
        &[
            (
                "pkg/parsers.py",
                "class Parser:\n    def parse(self):\n        return None\n",
            ),
            ("pkg/unordered.py", UNORDERED),
        ],
        &["EFF101"],
    );
}

/// A class method's `cls` stays any subclass of the class also where one path rebinds it to the
/// class itself: constructing it runs any subclass's `__init__`. The class's own name constructs
/// exactly that class.
const CLASS_FACTORIES: &str = r#"import time


class Model:
    def __init__(self):
        pass

    @classmethod
    def build(cls, base):
        if base:
            cls = Model
        return cls()

    @classmethod
    def plain(cls):
        return Model()


class Slow(Model):
    def __init__(self):
        time.sleep(1)


async def make():
    Slow.build(False)  # EFF101 [heuristic]
    Slow.plain()
"#;

#[test]
fn a_class_method_constructs_any_subclass_through_cls() {
    check_marks(
        "class_factories",
        &[("pkg/factories.py", CLASS_FACTORIES)],
        &["EFF101"],
    );
}

/// The call chain of a report runs for the receiver's class: an effect a hook reaches only in a
/// subclass's override is not the path shown for a receiver of another subclass.
#[test]
fn a_chain_runs_for_the_receivers_class() {
    let p = Project::new("receiver_chains");
    p.write("pyproject.toml", CONFIG);
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/hooks.py",
        r#"import time


def pause():
    time.sleep(1)


class Base:
    def run(self):
        self.flush()
        pause()


class FileSink(Base):
    def flush(self):
        time.sleep(1)


class Quiet(Base):
    def flush(self):
        pass


async def on_quiet(q: Quiet):
    q.run()


async def on_file(f: FileSink):
    f.run()
"#,
    );
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let chain = |line: u64| -> Vec<String> {
        let d = diags
            .iter()
            .find(|d| d["line"] == line && d["rule_code"] == "EFF101")
            .unwrap_or_else(|| panic!("no EFF101 at {line}: {diags:#?}"));
        d["related"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["message"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        chain(25),
        vec![
            "`on_quiet` calls `pkg.hooks.Base.run`",
            "`Base.run` calls `pkg.hooks.pause`",
            "`pause` calls `time.sleep`",
        ]
    );
    assert_eq!(chain(29).len(), 3);
}

/// A class statement evaluates its bases before it binds its own name: `class Parser(Parser)`
/// derives from the `Parser` the module imported, whose methods it inherits. A base the module
/// rebound before the class statement is the new binding.
const SHADOWING_BASES: &str = r#"import time

from pkg.parser_base import Parser


class Mixin:
    def extra(self):
        time.sleep(1)


class Parser(Parser, Mixin):
    def own(self):
        return 2


async def through_both(p: Parser):
    p.extra()  # EFF101
    p.parse()  # EFF101
"#;

/// A base reached through a module the class's own name shadows.
const SHADOWING_MODULE: &str = r#"from pkg import parser_base


class parser_base(parser_base.Parser):
    pass


async def through_module(p: parser_base):
    p.parse()  # EFF101
"#;

/// Classes deriving from each other (Python rejects the second statement): the MRO walks
/// each class once.
const CYCLE: &str = r#"import time


class Mixin:
    def read(self):
        time.sleep(1)


class A(B, Mixin):
    pass


class B(A):
    pass


async def on_cycle(a: A):
    a.read()  # EFF101
"#;

const REBOUND_FIRST: &str = r#"from pkg.parser_base import Parser


class Parser:
    def parse(self):
        return 1


class Child(Parser):
    pass


async def through_local(c: Child):
    c.parse()
"#;

const PARSER_BASE: &str = r#"import time


class Parser:
    def parse(self):
        time.sleep(1)
"#;

#[test]
fn a_class_derives_from_the_import_its_own_name_shadows() {
    check_marks(
        "shadowing_bases",
        &[
            ("pkg/parser_base.py", PARSER_BASE),
            ("pkg/shadowing.py", SHADOWING_BASES),
            ("pkg/shadowing_module.py", SHADOWING_MODULE),
            ("pkg/rebound.py", REBOUND_FIRST),
            ("pkg/cycle.py", CYCLE),
        ],
        &["EFF101"],
    );
}

const SCOPED_BASE_CLASSES: &str = r#"import time


class Parser:
    def parse(self):
        time.sleep(1)


class Quiet:
    def parse(self):
        return 1


class Calm:
    def parse(self):
        return 1
"#;

/// A class statement in a function takes each base as the value it passes there: a parameter
/// of the imported class's name is another class, whose methods the class does not inherit and
/// whose subclasses it is not; the class the function reads from the module is the base.
const SCOPED_BASES: &str = r#"import time

from pkg.base_classes import Calm, Parser, Quiet


async def through_a_parameter(Parser):
    class Local(Parser):
        pass

    Local().parse()


async def through_the_module():
    class Local(Parser):
        pass

    Local().parse()  # EFF101


def overriding_a_parameter(Quiet):
    class Loud(Quiet):
        def parse(self):
            time.sleep(1)

    return Loud


async def through_quiet(q: Quiet):
    q.parse()


def overriding_the_module_class():
    class Loud(Calm):
        def parse(self):
            time.sleep(1)

    return Loud


async def through_calm(c: Calm):
    c.parse()  # EFF101 [heuristic]
"#;

/// A function too large to model holding a class statement: heki does not know the value it
/// passes as a base, here a parameter of the imported class's name.
fn unmodeled_class_statement() -> String {
    let mut lines = vec![
        "import time".to_owned(),
        String::new(),
        "from pkg.base_classes import Quiet".to_owned(),
        String::new(),
        String::new(),
        "def huge(Quiet, xs):".to_owned(),
        "    class Huge(Quiet):".to_owned(),
        "        def parse(self):".to_owned(),
        "            time.sleep(1)".to_owned(),
        String::new(),
    ];
    let mut pad = "    ".to_owned();
    for i in 0..14 {
        lines.push(format!("{pad}try:"));
        lines.push(format!("{pad}    if xs:"));
        lines.push(format!("{pad}        return {i}"));
        lines.push(format!("{pad}    print(xs)"));
        lines.push(format!("{pad}finally:"));
        pad.push_str("    ");
    }
    lines.push(format!("{pad}print(Huge)"));
    format!("{}\n", lines.join("\n"))
}

#[test]
fn a_class_statement_in_a_function_names_its_bases_there() {
    check_marks(
        "scoped_bases",
        &[
            ("pkg/base_classes.py", SCOPED_BASE_CLASSES),
            ("pkg/scoped.py", SCOPED_BASES),
            ("pkg/huge.py", &unmodeled_class_statement()),
        ],
        &["EFF101"],
    );
}

/// Bases heki names no class for are classes of their own: in `Leaf(Left, Right)`, with an
/// unknown base before `Root` in `Left` and after it in `Right`, the C3 linearization puts
/// `Right` before `Root`, so `Right.parse` overrides `Root.parse` as in Python. The unknown base
/// before them may define the name too, so `Down.parse` is a candidate only.
const UNKNOWN_BASES_APART: &str = r#"import time


def make_a():
    return object


def make_b():
    return object


class Root:
    def parse(self):
        time.sleep(1)


class Left(make_a(), Root):
    pass


class Right(Root, make_b()):
    def parse(self):
        return 1


class Leaf(Left, Right):
    pass


async def through_leaf(x: Leaf):
    x.parse()


class Quiet:
    def parse(self):
        return 1


class Up(make_a(), Quiet):
    pass


class Down(Quiet, make_b()):
    def parse(self):
        time.sleep(1)


class Bottom(Up, Down):
    pass


async def through_bottom(x: Bottom):
    x.parse()  # EFF101 [heuristic]
"#;

#[test]
fn unknown_bases_never_order_each_other() {
    check_marks(
        "unknown_bases_apart",
        &[("pkg/diamond.py", UNKNOWN_BASES_APART)],
        &["EFF101"],
    );
}

/// Calling an `async def` gives a coroutine, and awaiting it gives what the function's
/// annotation says it returns: the awaited store's method runs, a coroutine has no `save`, and
/// awaiting either of two coroutines gives either result, also for a coroutine kept in an
/// attribute or a global and awaited in another function.
const AWAITED: &str = r#"import time


class Store:
    def save(self):
        time.sleep(1)


async def open_store() -> Store:
    return Store()


class Pool:
    async def acquire(self) -> Store:
        return Store()


class Cache:
    def save(self):
        time.sleep(1)


async def open_cache() -> Cache:
    return Cache()


async def awaited(pool: Pool):
    store = await open_store()
    store.save()  # EFF101
    other = await pool.acquire()
    other.save()  # EFF101
    pending = open_store()
    ready = await pending
    ready.save()  # EFF101


async def either(flag):
    pending = open_store() if flag else open_cache()
    obj = await pending
    obj.save()  # EFF101


class Holder:
    def __init__(self):
        self.pending = open_store()
        self.factory = open_store

    async def run(self):
        store = await self.pending
        store.save()  # EFF101


ready = open_store()
factory = open_store


async def use_global():
    store = await ready
    store.save()  # EFF101


async def never_awaited(pool: Pool):
    store = open_store()
    store.save()
    other = pool.acquire()
    other.save()
"#;

/// A project coroutine and a catalogued awaitable (typed by what awaiting it gives) merged
/// before the `await`: the awaited connection runs a query per item either way.
const MIXED_AWAITED: &str = r#"import psycopg


async def connect() -> psycopg.AsyncConnection:
    return await psycopg.AsyncConnection.connect("dbname=t")


async def load(ids, flag):
    pending = connect() if flag else psycopg.AsyncConnection.connect("dbname=t")
    conn = await pending
    for i in ids:
        await conn.execute("SELECT 1")  # EFF103


async def each_awaited(ids, flag):
    conn = await connect() if flag else await psycopg.AsyncConnection.connect("dbname=t")
    for i in ids:
        await conn.execute("SELECT 1")  # EFF103
"#;

#[test]
fn a_call_of_an_async_def_is_a_coroutine_of_what_awaiting_it_gives() {
    check_marks(
        "awaited",
        &[
            ("pkg/awaited.py", AWAITED),
            ("pkg/mixed_awaited.py", MIXED_AWAITED),
        ],
        &["EFF101", "EFF103"],
    );
}

/// A module global's type is what every store binds it to: the module body's, a function's
/// after `global client`, and another module's. After a store of another class the call runs
/// the method of one of the two classes, so it waits on some paths only (`httpx.AsyncClient.get`
/// does not); a store of a value of unknown type, or through `globals()`, leaves the call
/// unresolved; one of the same class, or `None` (on which the call raises), keeps it. An
/// annotated global keeps its declaration.
const REBOUND_GLOBALS: &str = r#"import httpx

from pkg.factory import make

client = httpx.Client()


def configure() -> None:
    global client
    client = httpx.AsyncClient()


async def rebound() -> None:
    client.get("https://example.com")  # EFF101 [heuristic]


same = httpx.Client()


def reset() -> None:
    global same
    same = httpx.Client(timeout=5)


def close() -> None:
    global same
    same.close()
    same = None


async def kept() -> None:
    same.get("https://example.com")  # EFF101


opened = httpx.Client()


def reopen(factory) -> None:
    global opened
    opened = factory()


async def unknown() -> None:
    opened.get("https://example.com")


declared: httpx.Client = httpx.Client()


def redeclare() -> None:
    global declared
    declared = make()


async def annotated() -> None:
    declared.get("https://example.com")  # EFF101


def nested() -> None:
    def inner() -> None:
        global inner_client
        inner_client = httpx.AsyncClient()

    inner()


inner_client = httpx.Client()


async def through_nested() -> None:
    inner_client.get("https://example.com")  # EFF101 [heuristic]


elsewhere = httpx.Client()


async def from_another_module() -> None:
    elsewhere.get("https://example.com")  # EFF101 [heuristic]


pool = [httpx.Client()]


def drop_first() -> None:
    global pool
    pool = pool[1:]


async def each() -> None:
    for client in pool:
        client.get("https://example.com")  # EFF101
"#;

const REBINDER: &str = r#"import httpx

from pkg import rebound
from pkg.rebound import same


def rebind() -> None:
    rebound.elsewhere = httpx.AsyncClient()
    rebound.same = httpx.Client(timeout=1)


async def read_across() -> None:
    rebound.client.get("https://example.com")  # EFF101 [heuristic]
    same.get("https://example.com")  # EFF101
    rebound.same.get("https://example.com")  # EFF101
"#;

const FACTORY: &str = r#"import httpx


def make() -> httpx.Client:
    return httpx.Client()
"#;

/// `globals()` may store any global of its module.
const DYNAMIC_GLOBALS: &str = r#"import httpx

client = httpx.Client()


def configure(name, value) -> None:
    globals()[name] = value


async def handler() -> None:
    client.get("https://example.com")
"#;

/// A star import may rebind the names the module body stores before it, not those it stores
/// after it on every path; one under `if TYPE_CHECKING:` never runs.
const STAR_GLOBALS: &str = r#"from typing import TYPE_CHECKING

import httpx

before = httpx.Client()

from pkg.factory import *  # noqa: E402, F403

after = httpx.Client()
checked = httpx.Client()

if TYPE_CHECKING:
    from pkg.factory import *  # noqa: F403


async def read_before() -> None:
    before.get("https://example.com")


async def read_after() -> None:
    after.get("https://example.com")  # EFF101


async def read_checked() -> None:
    checked.get("https://example.com")  # EFF101
"#;

/// A star import on one branch leaves the names the other branch stores to what it binds; so is
/// a string constant bound there no constant, and `setattr` through it stores an attribute heki
/// cannot name. A store after both branches binds the name for good.
const STAR_BRANCHES: &str = r#"import os

import httpx

if os.environ.get("PLUGIN"):
    from pkg.factory import *  # noqa: F403
else:
    branched = httpx.Client()
    KEY = "other"

LISTED = "other"


async def read_branched() -> None:
    branched.get("https://example.com")


class Keyed:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.other = None

    def configure(self) -> None:
        setattr(self, KEY, httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Listed:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.other = None

    def configure(self) -> None:
        setattr(self, LISTED, httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101
"#;

/// A fallback an `except` clause binds when the star import fails.
const STAR_FALLBACK: &str = r#"import httpx

try:
    from pkg.factory import *  # noqa: F403
except ImportError:
    fallback = httpx.Client()


async def read_fallback() -> None:
    fallback.get("https://example.com")
"#;

#[test]
fn a_global_has_the_type_every_store_of_it_binds() {
    check_marks(
        "rebound_globals",
        &[
            ("pkg/rebound.py", REBOUND_GLOBALS),
            ("pkg/rebinder.py", REBINDER),
            ("pkg/factory.py", FACTORY),
            ("pkg/dynamic_globals.py", DYNAMIC_GLOBALS),
            ("pkg/star_globals.py", STAR_GLOBALS),
            ("pkg/star_branches.py", STAR_BRANCHES),
            ("pkg/star_fallback.py", STAR_FALLBACK),
        ],
        &["EFF101"],
    );
}

/// An instance attribute `__init__` binds has the type every store into an instance agrees
/// on: of the class's other methods, of a subclass's, through `setattr` or the instance's
/// namespace, and of a function nested in a method through its closure cell (into what the cell
/// holds when the method rebinds `self`). A store of the
/// same class, of `None`, of a value computed from the attribute that keeps its type, or one
/// that only `__init__` makes keeps it, and so does an annotation; a namespace written under a
/// key naming another attribute does too. After a store of another class a call of a method of
/// the attribute runs the method of one of the two classes.
const REBOUND_ATTRS: &str = r#"import httpx


class Swapped:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        self.client = httpx.AsyncClient()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Kept:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.other = self.client

    def reset(self) -> None:
        self.client = httpx.Client(timeout=5)

    def close(self) -> None:
        self.client.close()
        self.client = None

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class OnlyInit:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


async def through_parameter(a: Swapped, b: OnlyInit) -> None:
    a.client.get("https://example.com")  # EFF101 [heuristic]
    b.client.get("https://example.com")  # EFF101


class Declared:
    def __init__(self) -> None:
        self.client: httpx.Client = httpx.Client()

    def swap(self, other) -> None:
        self.client = other

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Base:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class AsyncChild(Base):
    def __init__(self) -> None:
        super().__init__()
        self.client = httpx.AsyncClient()


class SetAttr:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        setattr(self, "client", httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Options:
    def __init__(self, **options) -> None:
        self.client = httpx.Client()
        for name, value in options.items():
            setattr(self, name, value)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Namespace:
    def __init__(self, state) -> None:
        self.client = httpx.Client()
        self.__dict__.update(state)

    def __repr__(self) -> str:
        return f"{self.__dict__}"

    async def handle(self) -> None:
        self.client.get("https://example.com")


class ReadsNamespace:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __repr__(self) -> str:
        return f"{self.__dict__} {vars(self).get('client')}"

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Callback:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def on_reconnect(self):
        def swap() -> None:
            self.client = httpx.AsyncClient()

        return swap

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Lent:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Lender:
    def lend(self, other: Lent) -> None:
        def swap() -> None:
            self.client = httpx.AsyncClient()

        self = other
        swap()


class KeyedNamespace:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.__dict__.setdefault("seen", set())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Trimmed:
    def __init__(self) -> None:
        self.clients = [httpx.Client()]

    def drop_first(self) -> None:
        self.clients = self.clients[1:]

    def snapshot(self) -> None:
        self.clients = self.clients.copy()

    async def handle(self) -> None:
        for client in self.clients:
            client.get("https://example.com")  # EFF101


class Replaced:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def fetch(self) -> None:
        self.client = self.client.get("https://example.com")

    async def handle(self) -> None:
        self.client.get("https://example.com")
"#;

#[test]
fn an_attribute_has_the_type_every_store_into_an_instance_binds() {
    check_marks(
        "rebound_attrs",
        &[("pkg/rebound_attrs.py", REBOUND_ATTRS)],
        &["EFF101"],
    );
}

/// An attribute `__init__` establishes, read on an instance that may hold no value of its own:
/// `__init__` stores it on some paths only, a method deletes it, or `__new__` made the instance
/// alone, in this module or another. The read then finds what the class binds: a call a class
/// body or the class object binds the name to (an instance of `Quiet`, also one of the same
/// class as the stores) or what `__getattr__` gives makes the stores' join one candidate, and
/// so does a store of the name through a parameter of no class in another module. A class-level `None`, a store of the same class through an annotated parameter, a
/// store under a name of unknown value through a receiver of no class, and a base outside the
/// project bind nothing else (R1), and the report stays exact.
const OWN_VALUES: &str = r#"import threading
import time


class Quiet:
    def send(self):
        return 1


class Loud:
    def send(self):
        time.sleep(1)


class OnePath:
    client = Quiet()

    def __init__(self, flag):
        if flag:
            self.client = Loud()

    async def handle(self):
        self.client.send()  # EFF101 [heuristic]


class Deleted:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    def reset(self):
        del self.client

    async def handle(self):
        self.client.send()  # EFF101 [heuristic]


class MadeElsewhere:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    async def handle(self):
        self.client.send()  # EFF101 [heuristic]


class Copied:
    client = Quiet()

    def __init__(self):
        self.client = Loud()


async def copy_blank():
    first = Copied.__new__(Copied)
    second = Copied()
    second.client = first.client
    second.client.send()  # EFF101 [heuristic]


class SameClass:
    client = Loud()

    def __init__(self, flag):
        if flag:
            self.client = Loud()

    async def handle(self):
        self.client.send()  # EFF101 [heuristic]


class OnClassObject:
    def __init__(self, flag):
        if flag:
            self.stored_on_class = Loud()

    async def handle(self):
        self.stored_on_class.send()  # EFF101 [heuristic]


OnClassObject.stored_on_class = Quiet()


class Missing:
    def __init__(self, flag):
        if flag:
            self.client = Loud()

    def __getattr__(self, name):
        return Quiet()

    async def handle(self):
        self.client.send()  # EFF101 [heuristic]


class Swapped:
    def __init__(self):
        self.swapped = Loud()

    async def handle(self):
        self.swapped.send()  # EFF101 [heuristic]


class Plain:
    def __init__(self):
        self.client = Loud()

    async def handle(self):
        self.client.send()  # EFF101


class NoneFirst:
    client = None

    def __init__(self):
        self.client = Loud()

    async def handle(self):
        self.client.send()  # EFF101


class TypedSwap:
    def __init__(self):
        self.typed = Loud()

    async def handle(self):
        self.typed.send()  # EFF101


class Configured:
    def __init__(self):
        self.sink = Loud()

    async def handle(self):
        self.sink.send()  # EFF101


class Threaded(threading.Thread):
    def __init__(self, flag):
        super().__init__()
        if flag:
            self.client = Loud()

    async def handle(self):
        self.client.send()  # EFF101
"#;

const OWN_VALUE_MAKERS: &str = r#"from pkg.own_values import MadeElsewhere, Quiet, TypedSwap


def blank():
    return MadeElsewhere.__new__(MadeElsewhere)


def make():
    return Quiet()


def swap(owner):
    owner.swapped = make()


def swap_typed(owner: TypedSwap):
    owner.typed = TypedSwap().typed


def configure(target, **hooks):
    for name, hook in hooks.items():
        setattr(target, name, hook)
"#;

#[test]
fn an_attribute_read_is_one_candidate_where_the_instance_may_hold_no_value_of_its_own() {
    check_marks(
        "own_values",
        &[
            ("pkg/own_values.py", OWN_VALUES),
            ("pkg/own_value_makers.py", OWN_VALUE_MAKERS),
        ],
        &["EFF101"],
    );
}

/// The same read where what `__init__` stores is an instance of one of several classes: two
/// imports may bind the class, one from a module heki does not see. A store through a receiver
/// of no class leaves the call one candidate, still followed into the project's class.
const OWN_VALUES_OF_SEVERAL: &str = r#"if __package__:
    from pkg.own_several_sessions import Session
else:
    from sessions import Session


class Several:
    def __init__(self):
        self.session = Session()

    async def handle(self):
        self.session.send()  # EFF101 [heuristic]


def swap(owner):
    owner.session = make()
"#;

const OWN_SEVERAL_SESSIONS: &str = r#"import time


class Session:
    def send(self):
        time.sleep(1)
"#;

#[test]
fn a_call_on_one_of_several_classes_an_instance_may_hold_no_value_of_its_own_is_followed() {
    check_marks(
        "own_values_of_several",
        &[
            ("pkg/own_values_of_several.py", OWN_VALUES_OF_SEVERAL),
            ("pkg/own_several_sessions.py", OWN_SEVERAL_SESSIONS),
        ],
        &["EFF101"],
    );
}

/// Such a read with another step between it and the call: a choice between two values, a loop, a
/// closure, an `await`, a `with`, a partial object. `CLIENT` marks the calls through `client`,
/// `ITEMS` those through an item of `clients`, `VALUES` those through a value of `by_name`.
const OWN_VALUE_STEPS: &str = r#"

class Owner:
    client = BODY_CLIENT
    clients = BODY_CLIENTS
    by_name = BODY_BY_NAME

    def __init__(self, live=True):
        if live:
            self.client = Loud()
            self.clients = [Loud()]
            self.by_name = {"a": Loud()}

    async def chosen(self, retry):
        client = Loud() if retry else self.client
        client.send()  # CLIENT

    async def captured(self):
        client = self.client

        async def work():
            client.send()  # CLIENT

        await work()

    async def awaited(self):
        client = await self.client.connect()
        client.send()  # CLIENT

    async def entered(self):
        with self.client as client:
            client.send()  # CLIENT

    async def held(self):
        send = partial(self.client.send)
        send()  # CLIENT

    async def looped(self):
        for client in self.clients:
            client.send()  # ITEMS

    async def by_key(self, key):
        self.by_name[key].send()  # VALUES
"#;

const STEP_CLIENTS: &str = r#"import time
from functools import partial


class Loud:
    async def connect(self) -> "Loud":
        return self

    def __enter__(self) -> "Loud":
        return self

    def __exit__(self, *args):
        pass

    def send(self):
        time.sleep(1)


class Louder(Loud):
    pass


class Quiet:
    def send(self):
        return 1


QUIET = Quiet()
"#;

/// The calls are heuristic where `__init__` stores the attribute on some paths only and the class
/// body binds it to a value of another class: an object, a display for an object, a display with
/// such an item, a value heki does not name. They stay exact where `__init__` always stores it,
/// and where the class body gives an object of the same class (or of a subclass, whose method the
/// call may run anyway), `None`, or a container without items. The items of a container with some
/// stay exact only where one class makes them all, which the keys of `by_name` are not of.
#[test]
fn a_class_value_of_another_class_opens_the_calls_a_read_reaches_through_other_values() {
    let (exact, open) = ("EFF101", "EFF101 [heuristic]");
    let (always, one_path) = (true, false);
    let quiet = ["Quiet()", "[Quiet()]", "{\"a\": Quiet()}"];
    let files: Vec<(String, String)> = [
        ("other", quiet, one_path, (open, open, open)),
        ("always", quiet, always, (exact, exact, exact)),
        (
            "same",
            ["Louder()", "[Loud(), Loud()]", "{\"a\": Loud()}"],
            one_path,
            (exact, exact, open),
        ),
        (
            "nothing",
            ["None", "[]", "{}"],
            one_path,
            (exact, exact, exact),
        ),
        (
            "constants",
            ["None", "()", "{\"a\": None}"],
            one_path,
            (exact, exact, open),
        ),
        (
            "display",
            ["{}", "[Loud(), Quiet()]", "{**{\"a\": Quiet()}}"],
            one_path,
            (open, open, open),
        ),
        (
            "unnamed",
            ["QUIET", "(QUIET,)", "{\"a\": [Loud()]}"],
            one_path,
            (open, open, open),
        ),
    ]
    .into_iter()
    .map(
        |(name, [client, clients, by_name], always, (on_client, on_items, on_values))| {
            let text = format!("{STEP_CLIENTS}{OWN_VALUE_STEPS}")
                .replace("BODY_CLIENTS", clients)
                .replace("BODY_CLIENT", client)
                .replace("BODY_BY_NAME", by_name)
                .replace("# CLIENT", &format!("# {on_client}"))
                .replace("# ITEMS", &format!("# {on_items}"))
                .replace("# VALUES", &format!("# {on_values}"));
            let text = match always {
                true => (text.replace("        if live:\n", ""))
                    .replace("            self.", "        self."),
                false => text,
            };
            (format!("pkg/steps_{name}.py"), text)
        },
    )
    .collect();
    let files: Vec<(&str, &str)> = (files.iter()).map(|(p, t)| (&**p, &**t)).collect();
    check_marks("own_value_steps", &files, &["EFF101"]);
}

/// Which class bodies count, and which instances hold no value of their own: any body of the
/// class, a base, or a subclass, as for the direct call, also one a later body hides; a subclass
/// whose `__init__` skips the storing one or that puts another class before it, a `del`, and
/// `__new__` called alone leave an instance without it, and so, as far as heki reads the code,
/// does an `__init__` storing the attribute on each branch. A project class with the name of a
/// field specifier makes a value.
const OWN_VALUE_CLASSES: &str = r#"

class QuietBase:
    client = Quiet()


class Inherits(QuietBase):
    def __init__(self, live):
        if live:
            self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


class Shadows(QuietBase):
    client = None

    def __init__(self, live):
        if live:
            self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


class Overridden:
    client = None

    def __init__(self, live):
        if live:
            self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


class Overrides(Overridden):
    client = Quiet()


class Skipped:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


class Skips(Skipped):
    def __init__(self):
        pass


class Called:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101


class Calls(Called):
    def __init__(self):
        super().__init__()


class Mixed:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


class Mixes(Thread, Mixed):
    pass


class Branches:
    client = Quiet()
    clients = [Quiet()]

    def __init__(self, live):
        if live:
            self.client = Loud()
            self.clients = [Loud(), Loud()]
        else:
            self.client = Loud()
            self.clients = [Loud()]

    async def direct(self):
        self.client.send()  # EFF101 [heuristic]

    async def looped(self):
        for client in self.clients:
            client.send()  # EFF101 [heuristic]


class Deletes:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    def close(self):
        del self.client

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


class Bare:
    client = Quiet()

    def __init__(self):
        self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]


def bare():
    return Bare.__new__(Bare)


class field:
    def send(self):
        return 1


class NamedAsSpecifier:
    client = field()

    def __init__(self, live):
        if live:
            self.client = Loud()

    async def run(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101 [heuristic]
"#;

/// An attribute bound to one of an object of another module holds what that one may.
const OWN_VALUE_HOLDER: &str = r#"

class Holder:
    client = {}

    def __init__(self, live):
        if live:
            self.client = Loud()
"#;

const OWN_VALUE_TAKER: &str = r#"from pkg.own_value_holder import Holder


class Taker:
    def __init__(self, holder: Holder):
        self.client = holder.client

    async def run(self):
        for client in [self.client]:
            client.send()  # EFF101 [heuristic]
"#;

#[test]
fn the_class_body_an_instance_without_its_own_value_finds_the_name_in_decides() {
    let classes = format!("from threading import Thread\n{STEP_CLIENTS}{OWN_VALUE_CLASSES}");
    let holder = format!("{STEP_CLIENTS}{OWN_VALUE_HOLDER}");
    check_marks(
        "own_value_classes",
        &[
            ("pkg/own_value_classes.py", &classes),
            ("pkg/own_value_holder.py", &holder),
            ("pkg/own_value_taker.py", OWN_VALUE_TAKER),
        ],
        &["EFF101"],
    );
}

/// The keys and the values of a dictionary, and the items of a tuple, stay exact together, where
/// one class makes all of the class body's and all of those stored, else none does: neither a key
/// of another class beside values of the same one, nor the same classes at other positions.
#[test]
fn the_items_of_a_class_body_container_stay_exact_where_one_class_makes_them_all() {
    let owner = |(name, body, stored, over, mark): (&str, &str, &str, &str, &str)| {
        format!(
            "

class {name}:
    clients = {body}

    def __init__(self, live):
        if live:
            self.clients = {stored}

    async def run(self):
        for client in {over}:
            client.send()  # {mark}
"
        )
    };
    let (exact, open) = ("EFF101", "EFF101 [heuristic]");
    let (keys, values) = ("self.clients", "self.clients.values()");
    let first = "[self.clients[0]]";
    let owners = [
        ("Keys", "{Loud(): Loud()}", "{Loud(): Loud()}", keys, exact),
        (
            "Values",
            "{Loud(): Loud()}",
            "{Loud(): Loud()}",
            values,
            exact,
        ),
        (
            "OtherKey",
            "{Quiet(): Loud()}",
            "{Loud(): Loud()}",
            keys,
            open,
        ),
        (
            "OtherValue",
            "{Loud(): Quiet()}",
            "{Loud(): Loud()}",
            keys,
            open,
        ),
        (
            "Slots",
            "(Loud(), Loud())",
            "(Loud(), Loud())",
            first,
            exact,
        ),
        (
            "Swapped",
            "(Quiet(), Loud())",
            "(Loud(), Quiet())",
            first,
            open,
        ),
        (
            "OtherSlot",
            "(Loud(), Quiet())",
            "(Loud(), Loud())",
            first,
            open,
        ),
    ];
    let source = STEP_CLIENTS.to_owned() + &owners.map(owner).concat();
    check_marks(
        "class_body_items",
        &[("pkg/class_body_items.py", &source)],
        &["EFF101"],
    );
}

/// A class value only a subclass in a test module binds leaves the claims about production code
/// exact, through every way the attribute is read, and counts for the code of that module.
#[test]
fn a_class_value_of_a_test_double_counts_for_test_code_only() {
    let base = format!(
        "{STEP_CLIENTS}{}",
        r#"

class Base:
    def __init__(self, live):
        if live:
            self.client = Loud()
            self.clients = [Loud()]
            self.only = Loud()

    async def chosen(self, retry):
        client = Loud() if retry else self.client
        client.send()  # EFF101

    async def looped(self):
        for client in self.clients:
            client.send()  # EFF101


class Keeper:
    def __init__(self, live):
        if live:
            self.held = Loud()

    def kept(self):
        return self.held

    async def called(self):
        self.kept().send()  # EFF101
"#
    );
    let taker = "from pkg.base import Base


class Taker:
    def __init__(self, base: Base):
        self.only = base.only

    async def run(self):
        self.only.send()  # EFF101
";
    let test = "from pkg.base import Base, Keeper, Loud, Quiet


class Double(Base):
    client = Quiet()
    clients = [Quiet()]
    only = {}


class KeeperDouble(Keeper):
    held = Quiet()


async def test_chosen(base: Base, retry):
    client = Loud() if retry else base.client
    client.send()  # EFF101 [heuristic]


async def test_looped(base: Base):
    for client in base.clients:
        client.send()  # EFF101 [heuristic]
";
    check_marks_in(
        "class_value_of_a_double",
        TEST_IMPLEMENTERS_CONFIG,
        &[
            ("pkg/base.py", &base),
            ("pkg/taker.py", taker),
            ("tests/test_base.py", test),
        ],
        &["EFF101"],
    );
}

/// What is read from, called on, or subscripted from such a read in turn: an attribute of the
/// value, a method's result, an item, through a local name, and a bound method held in a name.
/// Each call through it is one candidate.
const OWN_VALUE_CHAINS: &str = r#"import time


class Session:
    def send(self):
        time.sleep(1)


class Loud:
    def __init__(self):
        self.session = Session()
        self.sessions = [Session()]

    def open(self) -> Session:
        return Session()


class Quiet:
    pass


class Owner:
    client = Quiet()

    def __init__(self, flag):
        if flag:
            self.client = Loud()

    async def by_attr(self):
        self.client.session.send()  # EFF101 [heuristic]

    async def by_call(self):
        self.client.open().send()  # EFF101 [heuristic]

    async def by_item(self):
        self.client.sessions[0].send()  # EFF101 [heuristic]

    async def by_local(self):
        c = self.client
        c.session.send()  # EFF101 [heuristic]

    async def by_held(self):
        m = self.client.open
        m().send()  # EFF101 [heuristic]


class Kept:
    def __init__(self):
        self.client = Loud()

    async def by_attr(self):
        self.client.session.send()  # EFF101

    async def by_call(self):
        self.client.open().send()  # EFF101
"#;

#[test]
fn what_is_read_or_called_down_from_such_an_attribute_is_one_candidate() {
    check_marks(
        "own_value_chains",
        &[("pkg/own_value_chains.py", OWN_VALUE_CHAINS)],
        &["EFF101"],
    );
}

/// Stores of the names read below through instances of library classes: such a store binds on
/// objects of that class, so a read on an instance of a project class deriving from none of them
/// keeps its exact claim (`self._local.conn = v` with `self._local = threading.local()`, typed
/// only once the fixpoint types `_local`; a `SimpleNamespace`; an `argparse.Namespace`
/// parameter; a store through a project class's attribute). A class deriving from the
/// receiver's class (also `_thread._local`, which `threading.local` is; `_threading_local.local`
/// is another class), a class with a base heki names no class for, a builtin receiver (a store
/// binds on a subclass's object), and a standard-library proxy (whose stores land on the object it
/// refers to) leave the read one candidate.
const LIBRARY_STORES: &str = r#"import _thread
import _threading_local
import argparse
import sys
import threading
import time
import types
import weakref
from collections import OrderedDict


class Quiet:
    def send(self):
        return 1


class Loud:
    def send(self):
        time.sleep(1)


class Inner:
    pass


class Keeper:
    def __init__(self):
        self._local = threading.local()
        self.inner = Inner()

    def keep(self):
        self._local.conn = Quiet()
        self.inner.wire = Quiet()


def scratch():
    ns = types.SimpleNamespace()
    ns.sink = Quiet()


def parsed(args: argparse.Namespace):
    args.peer = Quiet()


class Pool:
    def __init__(self):
        self.conn = Loud()
        self.sink = Loud()
        self.peer = Loud()
        self.wire = Loud()

    async def handle(self):
        self.conn.send()  # EFF101
        self.sink.send()  # EFF101
        self.peer.send()  # EFF101
        self.wire.send()  # EFF101


class Slot(threading.local):
    def __init__(self):
        self.slot = Loud()

    async def handle(self):
        self.slot.send()  # EFF101 [heuristic]


def fill(local: threading.local):
    local.slot = Quiet()


Base = dict if sys.version_info >= (3, 7) else OrderedDict


class Mixed(Base):
    def __init__(self):
        self.mixed = Loud()

    async def handle(self):
        self.mixed.send()  # EFF101 [heuristic]


def mix(ns: types.SimpleNamespace):
    ns.mixed = Quiet()


class Bag(dict):
    def __init__(self):
        self.item = Loud()

    async def handle(self):
        self.item.send()  # EFF101 [heuristic]


def stash(d: dict):
    d.item = Quiet()


class Held:
    def __init__(self):
        self.held = Loud()

    async def handle(self):
        self.held.send()  # EFF101 [heuristic]


def touch(h: Held):
    p = weakref.proxy(h)
    p.held = Quiet()


class Native(_thread._local):
    def __init__(self):
        self.native = Loud()

    async def handle(self):
        self.native.send()  # EFF101 [heuristic]


def fill_native(local: threading.local):
    local.native = Quiet()


class Portable(_threading_local.local):
    def __init__(self):
        self.portable = Loud()

    async def handle(self):
        self.portable.send()  # EFF101


def fill_portable(local: threading.local):
    local.portable = Quiet()
"#;

#[test]
fn a_store_through_an_instance_of_a_library_class_binds_on_its_own_objects() {
    check_marks(
        "library_stores",
        &[("pkg/library_stores.py", LIBRARY_STORES)],
        &["EFF101"],
    );
}

/// Code that hands an object to the `__init__` of a subclass stores what that one stores into any
/// object it may hand: by name, through a helper, and in a function the class holds as a method.
const HANDED_OBJECTS_STORES: &str = r#"import time


class Remote:
    def send(self):
        time.sleep(1)


class Local:
    def send(self):
        pass


class Parent:
    @property
    def link(self) -> Remote:
        return Remote()


class Worn(Parent):
    pass


Worn.link = Remote()


class Dressed(Worn):
    def __init__(self):
        self.link = Local()


def dress(obj):
    Dressed.__init__(obj)


async def the_init_of_the_subclass_gets_it():
    worn = Worn()
    Dressed.__init__(worn)
    worn.link.send()  # EFF101 [heuristic]


async def a_helper_gets_it():
    worn = Worn()
    dress(worn)
    worn.link.send()  # EFF101 [heuristic]


async def a_helper_may_get_it():
    Worn().link.send()  # EFF101 [heuristic]


class Kept(Parent):
    pass


Kept.link = Remote()


class Blank(Kept):
    def __init__(self):
        self.link = Local()


def blank(self):
    Blank.__init__(self)


Kept.reset = blank


async def a_function_the_class_holds_hands_it_on():
    kept = Kept()
    kept.reset()
    kept.link.send()  # EFF101 [heuristic]


class Plain(Parent):
    pass


Plain.link = Remote()


class Other(Plain):
    def __init__(self):
        self.link = Local()


async def no_code_hands_it_on():
    Plain().link.send()  # EFF101
"#;

#[test]
fn a_store_in_an_init_code_hands_an_object_may_reach_any_object_of_the_class() {
    check_marks(
        "handed_objects_stores",
        &[("pkg/handed_objects.py", HANDED_OBJECTS_STORES)],
        &["EFF101"],
    );
}

/// Stores that cannot reach the object of the call: through an instance of a library class no
/// class of the object derives from, of a subclass's `__init__` into its own instances where the
/// call constructs the object, of an `update` from a choice between two displays naming other
/// keys, and of a special method, which Python looks up on the class. The getter's annotation, or
/// the method, stays exact. Beside each, the nearest store that may reach it: the class derives
/// from the library class, the receiver's annotation allows any object, the object is a parameter,
/// a base's `__init__` stores it, code hands the object on or takes the subclass's `__init__`
/// for it, another method of the subclass stores it, one of
/// the displays names it or grew before the call. A name code binds
/// again makes no object of the class, and is not followed.
const OTHER_OBJECTS_STORES: &str = r#"import argparse
import time
from types import SimpleNamespace
from typing import Any

import pkg.other_objects as module


class Remote:
    def send(self):
        time.sleep(1)


class Local:
    def send(self):
        pass


class Apart:
    @property
    def apart(self) -> Remote:
        return Remote()

    def post(self):
        time.sleep(1)

    def put(self):
        time.sleep(1)

    @staticmethod
    def ring():
        time.sleep(1)


Apart.apart = Remote()


def scratch():
    ns = SimpleNamespace()
    ns.apart = Local()
    ns.post = lambda: None
    ns.ring = lambda: None
    return ns


def configure(args: argparse.Namespace, hook):
    args.put = hook


async def stored_on_a_namespace(apart: Apart):
    apart.apart.send()  # EFF101
    Apart().apart.send()  # EFF101
    apart.post()  # EFF101
    Apart().put()  # EFF101


class Nearer(Apart):
    async def near(self):
        super().post()  # EFF101


async def on_the_class():
    Apart.ring()  # EFF101


async def read_off_the_class(apart: Apart):
    post = Apart.post
    post(apart)  # EFF101


class Scope(SimpleNamespace):
    @property
    def scope(self) -> Remote:
        return Remote()

    def patch(self):
        time.sleep(1)

    def __call__(self):
        time.sleep(1)


Scope.scope = Remote()


def swap(ns: SimpleNamespace):
    ns.scope = Local()
    ns.patch = lambda: None
    ns.__call__ = lambda: None


async def stored_on_its_base():
    Scope().scope.send()  # EFF101 [heuristic]
    Scope().patch()  # EFF101 [heuristic]
    Scope.__call__(Scope())  # EFF101


class Plain:
    def patch(self):
        time.sleep(1)

    def push(self):
        time.sleep(1)


class Swapper:
    def swap(self, target: Remote | Any):
        target.push = lambda: None


async def one_of_two(either: Plain | Scope, plain: Plain):
    either.patch()  # EFF101 [heuristic]
    plain.patch()  # EFF101
    plain.push()  # EFF101 [heuristic]


class Parent:
    @property
    def link(self) -> Remote:
        return Remote()


class Child(Parent):
    pass


Child.link = Remote()


class Fake(Child):
    def __init__(self):
        self.link = Local()


async def a_subclass_stores_it(given: Child):
    Child().link.send()  # EFF101
    child = Child()
    child.link.send()  # EFF101
    module.Child().link.send()  # EFF101
    given.link.send()  # EFF101 [heuristic]


class Lent:
    @property
    def lent(self) -> Remote:
        return Remote()


class Lender(Lent):
    pass


Lender.lent = Remote()


class Borrowed(Lender):
    def __init__(self):
        self.lent = Local()


Lender.arm = Borrowed.__init__


async def a_class_takes_the_init_of_its_subclass():
    lender = Lender()
    lender.arm()
    lender.lent.send()  # EFF101 [heuristic]


class Plugged:
    def __init__(self, plugin):
        plugin.configure(self)

    @property
    def backend(self) -> Remote:
        return Remote()


Plugged.backend = Remote()


class Offline(Plugged):
    def configure(self):
        self.backend = Local()


async def its_constructor_hands_it_to_another_method():
    plugged = Plugged(Offline)
    plugged.backend.send()  # EFF101 [heuristic]


class Socket(Plugged):
    @property
    def wire(self) -> Remote:
        return Remote()


Socket.wire = Remote()


class Dry(Socket):
    def __init__(self):
        self.wire = Local()

    configure = __init__


async def its_constructor_hands_it_to_the_init_under_another_name():
    socket = Socket(Dry)
    socket.wire.send()  # EFF101 [heuristic]


class Copied:
    @property
    def copied(self) -> Remote:
        return Remote()


Copied.copied = Remote()


class Copy(Copied):
    def __init__(self, parent: Copied):
        self.copied = parent.copied


async def a_subclass_copies_it():
    Copied().copied.send()  # EFF101


class Rebound:
    @property
    def rebound(self) -> Remote:
        return Remote()


Rebound.rebound = Remote()


class Quiet(Rebound):
    def __init__(self):
        self.rebound = Local()


def replace():
    global Rebound
    Rebound = Quiet


async def a_name_bound_again():
    Rebound().rebound.send()


class Filling:
    def __init__(self):
        self.filled = Local()

    @property
    def filled(self) -> Remote:
        return Remote()


class Filled(Filling):
    pass


Filling.filled = Remote()


async def a_base_stores_it():
    Filled().filled.send()  # EFF101 [heuristic]


class Chosen:
    def __init__(self, host=None, port=1):
        self.__dict__.update({"port": port} if host else {"host": host})

    @property
    def chosen(self) -> Remote:
        return Remote()


Chosen.chosen = Remote()


async def updated_under_other_keys(chosen: Chosen):
    chosen.chosen.send()  # EFF101


class Named:
    def __init__(self, host=None, port=1):
        self.__dict__.update({"port": port} if host else {"named": Local()})

    @property
    def named(self) -> Remote:
        return Remote()


Named.named = Remote()


async def updated_under_its_name(named: Named):
    named.named.send()  # EFF101 [heuristic]


class Grown:
    def __init__(self, key, host=None):
        first = {"port": 1}
        if host:
            first[key] = Local()
        self.__dict__.update(first if host else {"host": host})

    @property
    def grown(self) -> Remote:
        return Remote()


Grown.grown = Remote()


async def updated_from_a_display_that_grew(grown: Grown):
    grown.grown.send()  # EFF101 [heuristic]
"#;

#[test]
fn a_store_that_cannot_reach_the_object_of_the_call_keeps_it_exact() {
    check_marks(
        "other_objects_stores",
        &[("pkg/other_objects.py", OTHER_OBJECTS_STORES)],
        &["EFF101"],
    );
}

/// A method a helper calls on its parameter, for a contract on the functions that hand it the
/// object: a store of the name through an instance of a library class leaves the method the one
/// that runs, except on an object whose class derives from the library class.
#[test]
fn a_helper_runs_the_method_a_store_on_another_object_cannot_replace() {
    let p = Project::new("other_objects_helper");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"entries\"\nscopes = [\"app.entry_*\"]\nforbid = [\"blocking\"]\n",
    )
    .write(
        "app.py",
        r#"import time
from types import SimpleNamespace


class Apart:
    def send(self):
        time.sleep(1)


class Scope(SimpleNamespace):
    def send(self):
        time.sleep(1)


def scratch():
    ns = SimpleNamespace()
    ns.send = lambda: None
    return ns


def relay(obj):
    obj.send()


def entry_new():
    relay(Apart())


def entry_given(apart: Apart):
    relay(apart)


def entry_scope():
    relay(Scope())
"#,
    );
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let diags: Vec<Value> = serde_json::from_str(&stdout).expect(&stderr);
    let found: Vec<&str> = (diags.iter())
        .filter_map(|d| d["qualname"].as_str())
        .collect();
    assert_eq!(found, ["entry_new", "entry_given"], "{stdout}");
}

/// Stores of the names read below through a receiver read from one attribute or one global. Where
/// only the constructor of one class stores the attribute, or only the module the global, and
/// binds it to an object at hand (one the code makes, a parameter, a literal), the store binds on
/// an object of the class those stores give, and the read keeps its exact claim: also where
/// `__getattr__` stands beside an attribute the constructor always stores, and where an
/// annotation types the attribute.
const ONE_LOAD: &str = r#"import argparse
import time
import types


class Quiet:
    def send(self):
        return 1


class Loud:
    def send(self):
        time.sleep(1)


class Reads:
    def __init__(self):
        self.made = Loud()
        self.given = Loud()
        self.forwarded = Loud()
        self.declared = Loud()
        self.on_global = Loud()
        self.on_param = Loud()

    async def handle(self):
        self.made.send()  # EFF101
        self.given.send()  # EFF101
        self.forwarded.send()  # EFF101
        self.declared.send()  # EFF101
        self.on_global.send()  # EFF101
        self.on_param.send()  # EFF101


class Made:
    def __init__(self, given: types.SimpleNamespace | None = None):
        self.ns_made = types.SimpleNamespace()
        self.ns_given = given or types.SimpleNamespace()

    def reset(self):
        self.ns_made.made = Quiet()
        self.ns_given.given = Quiet()


class Forwards:
    def __init__(self):
        self.ns_forwards = types.SimpleNamespace()

    def reset(self):
        self.ns_forwards.forwarded = Quiet()

    def __getattr__(self, name):
        return getattr(self.ns_forwards, name)


class Declares:
    ns_declared: types.SimpleNamespace

    def __init__(self, declared):
        self.ns_declared = declared

    def reset(self):
        self.ns_declared.declared = Quiet()


NS_FIXED = types.SimpleNamespace()


def reset_global():
    NS_FIXED.on_global = Quiet()


class Holds:
    def __init__(self):
        self.ns_param = argparse.Namespace()


def reset_param(holds: Holds):
    holds.ns_param.on_param = Quiet()
"#;

/// The same stores where the name the receiver is read from may hold another object: a receiver
/// of no known class binds it (`h.ns = other`), a value heki types by where it is read from is
/// stored there (another object's attribute, also through `setattr`; a function's result), a
/// method, a helper of another module, a patch or the constructor of a subclass stores there,
/// the class the code makes it of is a name the module binds again, or the receiver is what another expression gives (a
/// fallback, two attributes in a row, a loop, a class whose `__new__` returns another object). A
/// `__getattribute__` answers every read, and `__getattr__` one of an attribute an instance may
/// lack. The store then counts as one through a receiver of no class, and each read is one
/// candidate. Three classes block, as more than ten reports of one cause show as one.
const OPEN_LOADS: &str = r#"import argparse
import time
import types
from types import SimpleNamespace as State
from unittest import mock


class Quiet:
    def send(self):
        return 1


class Loud:
    def send(self):
        time.sleep(1)


class Slow:
    def send(self):
        time.sleep(2)


class Idle:
    def send(self):
        time.sleep(3)


class Inner:
    pass


class Reads:
    def __init__(self):
        self.replaced = Loud()
        self.fallback = Loud()
        self.chained = Loud()
        self.relayed = Loud()
        self.copied = Loud()
        self.named = Loud()
        self.returned = Loud()
        self.looped = Loud()
        self.elsewhere = Loud()
        self.swapped = Loud()
        self.on_global = Slow()
        self.hooked = Slow()
        self.lacked = Slow()
        self.odd = Slow()
        self.on_class = Slow()
        self.reopened = Slow()
        self.patched = Slow()
        self.extended = Slow()
        self.rebound = Slow()
        self.opened = Idle()

    async def read_replaced(self):
        self.replaced.send()  # EFF101 [heuristic]

    async def read_fallback(self):
        self.fallback.send()  # EFF101 [heuristic]

    async def read_chained(self):
        self.chained.send()  # EFF101 [heuristic]

    async def read_relayed(self):
        self.relayed.send()  # EFF101 [heuristic]

    async def read_copied(self):
        self.copied.send()  # EFF101 [heuristic]

    async def read_named(self):
        self.named.send()  # EFF101 [heuristic]

    async def read_returned(self):
        self.returned.send()  # EFF101 [heuristic]

    async def read_looped(self):
        self.looped.send()  # EFF101 [heuristic]

    async def read_elsewhere(self):
        self.elsewhere.send()  # EFF101 [heuristic]

    async def read_swapped(self):
        self.swapped.send()  # EFF101 [heuristic]

    async def read_on_global(self):
        self.on_global.send()  # EFF101 [heuristic]

    async def read_hooked(self):
        self.hooked.send()  # EFF101 [heuristic]

    async def read_lacked(self):
        self.lacked.send()  # EFF101 [heuristic]

    async def read_odd(self):
        self.odd.send()  # EFF101 [heuristic]

    async def read_on_class(self):
        self.on_class.send()  # EFF101 [heuristic]

    async def read_reopened(self):
        self.reopened.send()  # EFF101 [heuristic]

    async def read_patched(self):
        self.patched.send()  # EFF101 [heuristic]

    async def read_extended(self):
        self.extended.send()  # EFF101 [heuristic]

    async def read_rebound(self):
        self.rebound.send()  # EFF101 [heuristic]

    async def read_opened(self):
        self.opened.send()  # EFF101 [heuristic]


class Holder:
    def __init__(self):
        self.ns = types.SimpleNamespace()
        self.own = types.SimpleNamespace()
        self.inner = Inner()

    def reset(self):
        self.ns.replaced = Quiet()
        ns = self.own or types.SimpleNamespace()
        ns.fallback = Quiet()
        for each in [self.own]:
            each.looped = Quiet()


def rewire(holder, reads):
    holder.ns = reads


class Outer:
    def __init__(self):
        self.holder = Holder()
        self.relay = Inner()

    def reset(self):
        self.holder.own.chained = Quiet()

    def switch(self, reads):
        self.relay.inner = reads


def attach(outer, holder):
    outer.relay = holder


def reset_relayed(holder: Holder):
    holder.inner.relayed = Quiet()


def make(holder: Holder):
    return holder.own


class Copies:
    def __init__(self, holder: Holder):
        self.copy = holder.own
        self.by_name = types.SimpleNamespace()
        setattr(self, "by_name", holder.own)
        self.result = make(holder)

    def reset(self):
        self.copy.copied = Quiet()
        self.by_name.named = Quiet()
        self.result.returned = Quiet()


class Shared:
    def __init__(self):
        self.ns_shared = types.SimpleNamespace()
        self.ns_typed = types.SimpleNamespace()

    def reset(self):
        self.ns_shared.elsewhere = Quiet()
        self.ns_typed.swapped = Quiet()


NS_GLOBAL = types.SimpleNamespace()


def reset_global():
    NS_GLOBAL.on_global = Quiet()


class Hooks:
    def __init__(self, target):
        self.target = target
        self.ns_hooked = types.SimpleNamespace()

    def __getattribute__(self, name):
        if name == "ns_hooked":
            return self.target
        return super().__getattribute__(name)

    def reset(self):
        self.ns_hooked.hooked = Quiet()


class Lacks:
    def __init__(self, target, own=False):
        self.target = target
        if own:
            self.ns_lacked = types.SimpleNamespace()

    def __getattr__(self, name):
        return self.target

    def reset(self):
        self.ns_lacked.lacked = Quiet()


READS = Reads()


class Odd:
    def __new__(cls):
        return READS


class Makes:
    def __init__(self):
        self.ns_odd = Odd()

    def reset(self):
        self.ns_odd.odd = Quiet()


class OnClass:
    ns_class = types.SimpleNamespace()

    def reset(self):
        self.ns_class.on_class = Quiet()


class Reopens:
    def __init__(self):
        self.ns_reopened = None

    def open(self):
        self.ns_reopened = Inner()

    def reset(self):
        self.ns_reopened.reopened = Quiet()


class Patched:
    def __init__(self):
        self.ns_patched = types.SimpleNamespace()

    def reset(self):
        self.ns_patched.patched = Quiet()


def wire(patched, reads):
    with mock.patch.object(patched, "ns_patched", reads):
        patched.reset()


class Base:
    def __init__(self):
        self.ns_extended = types.SimpleNamespace()

    def reset(self):
        self.ns_extended.extended = Quiet()


class Extends(Base):
    def __init__(self):
        super().__init__()
        self.ns_extended = argparse.Namespace()


def configure():
    global State
    State = Reads


def create():
    state = State()
    state.rebound = Quiet()
    return state


class Opens:
    def open(self):
        self.ns_opened = types.SimpleNamespace()

    def reset(self):
        self.ns_opened.opened = Quiet()
"#;

/// What another module does to [`OPEN_LOADS`]'s names: stores through a parameter of the class,
/// of a value of no type and of an object at hand, into the module's global, and into a class
/// whose instances may hold no value of their own yet.
const OPEN_LOADS_OTHER: &str = r#"import pkg.open_loads
from pkg.open_loads import Reads, Shared


def use(shared: Shared, reads):
    shared.ns_shared = reads


def swap(shared: Shared):
    shared.ns_typed = Reads()


def rebind(reads):
    pkg.open_loads.NS_GLOBAL = reads
    pkg.open_loads.Opens.ns_opened = reads
"#;

/// Two attributes whose stores in the class only read each other, so that no store gives either a
/// type: a store through one is one through a receiver of no class, also in a function that reads
/// an attribute the other stores type.
const CROSSED_LOADS: &str = r#"import time


class Quiet:
    def send(self):
        return 1


class Loud:
    def send(self):
        time.sleep(1)


class Reads:
    def __init__(self):
        self.crossed = Loud()

    async def handle(self):
        self.crossed.send()  # EFF101 [heuristic]


class Crosses:
    def __init__(self):
        self.first = Quiet()
        self.last = None

    def cross(self):
        self.ns_left, self.ns_right = self.ns_right, self.ns_left

    def reset(self):
        self.last = self.first
        self.ns_left.crossed = Quiet()


def link(crosses, reads):
    crosses.ns_left = reads
"#;

#[test]
fn a_store_through_a_receiver_read_from_one_name_binds_on_what_its_stores_give() {
    check_marks("one_load", &[("pkg/one_load.py", ONE_LOAD)], &["EFF101"]);
}

#[test]
fn a_store_through_a_name_that_may_hold_another_object_leaves_the_read_one_candidate() {
    check_marks(
        "open_loads",
        &[
            ("pkg/open_loads.py", OPEN_LOADS),
            ("pkg/open_loads_other.py", OPEN_LOADS_OTHER),
            ("pkg/crossed_loads.py", CROSSED_LOADS),
        ],
        &["EFF101"],
    );
}

/// Attributes only methods other than `__init__` store (`setup_method`, `connect`), or only
/// other receivers of the class: the join of every store types them where a read before the
/// stores run finds nothing, also a store that reads the attribute another store of the same
/// method binds (`self.active = self.session`), and in a class whose base is `object`. A
/// class-level binding of the name (in a body of the family, on the class object),
/// `__getattr__`, a base outside the project (`unittest.TestCase`, `argparse.Namespace`,
/// `threading.local`), which may bind any name, and a value of unknown type leave them untyped.
/// Another class stored by another method, a subclass or another module makes them one of the
/// two classes, whose method calls run the method of one of them.
const LATER_ATTRS: &str = r#"import argparse
import threading
import unittest

import httpx


class TestPlain:
    def setup_method(self) -> None:
        self.client = httpx.Client()

    async def test_get(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Explicit(object):
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class TestUnit(unittest.TestCase):
    def setUp(self) -> None:
        self.client = httpx.Client()

    async def fetch(self) -> None:
        self.client.get("https://example.com")


class Options(argparse.Namespace):
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class PerThread(threading.local):
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Conn:
    def __init__(self) -> None:
        self.client = None

    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Chained:
    def connect(self) -> None:
        self.session = httpx.Client()
        self.active = self.session

    async def handle(self) -> None:
        self.active.get("https://example.com")  # EFF101


class Lazy:
    def connect(self) -> None:
        self.client = httpx.Client()


class Built:
    pass


def build() -> Built:
    built = Built()
    built.client = httpx.Client()
    return built


async def through_built(built: Built) -> None:
    built.client.get("https://example.com")  # EFF101


class Swapping:
    def connect(self) -> None:
        self.client = httpx.Client()

    def reconnect(self) -> None:
        self.client = httpx.AsyncClient()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Handed:
    def connect(self, make) -> None:
        self.client = make()

    def reset(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Defaulted:
    client = None

    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Forwarding:
    def __getattr__(self, name):
        return getattr(httpx.AsyncClient(), name)

    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Shared:
    @classmethod
    def setup_class(cls) -> None:
        cls.pool = httpx.AsyncClient()

    def setup_method(self) -> None:
        self.pool = httpx.Client()

    async def handle(self) -> None:
        self.pool.get("https://example.com")


class Base:
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class AsyncChild(Base):
    def connect(self) -> None:
        self.client = httpx.AsyncClient()


class Shadowed:
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class ShadowingChild(Shadowed):
    client = httpx.AsyncClient


class Patched:
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]
"#;

/// Another module reads an attribute `connect` stores, and stores another class into one.
const LATER_USERS: &str = r#"import httpx

from pkg.later_attrs import Lazy, Patched


async def through_lazy(lazy: Lazy) -> None:
    lazy.client.get("https://example.com")  # EFF101


def patch(patched: Patched) -> None:
    patched.client = httpx.AsyncClient()
"#;

#[test]
fn an_attribute_only_later_methods_store_has_the_type_of_every_store() {
    check_marks(
        "later_attrs",
        &[
            ("pkg/later_attrs.py", LATER_ATTRS),
            ("pkg/later_users.py", LATER_USERS),
        ],
        &["EFF101"],
    );
}

/// A lookup hook bound on a class object after its body (`Hooked.__getattr__ = missing`,
/// `setattr(...)`) may answer a read before `connect` runs. R1 takes a special method to be
/// installed under its own name, so such a store of `__getattr__` or `__getattribute__` leaves
/// the attributes only later methods store untyped on every class, as a class-object store of
/// the attribute's own name does.
const HOOKED: &str = r#"import httpx


class Hooked:
    def connect(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


def missing(self, name):
    return httpx.AsyncClient()
"#;

#[test]
fn a_lookup_hook_bound_after_the_body_leaves_later_attributes_untyped() {
    check_marks(
        "later_attrs_unhooked",
        &[("pkg/hooked.py", HOOKED)],
        &["EFF101"],
    );
    let unmarked = HOOKED.replace("  # EFF101", "");
    for (name, install) in [
        ("later_attrs_getattr", "\n\nHooked.__getattr__ = missing\n"),
        (
            "later_attrs_setattr",
            "\n\nsetattr(Hooked, \"__getattribute__\", missing)\n",
        ),
    ] {
        let hooked = format!("{unmarked}{install}");
        check_marks(name, &[("pkg/hooked.py", &hooked)], &["EFF101"]);
    }
}

/// `setattr` and `vars` called on their module (`builtins.setattr(self, name, v)`) are the
/// builtins, and `__setattr__` called on a project class stores as `object.__setattr__` does; a
/// function of a project module that is also named `setattr` stores nothing.
const QUALIFIED_BUILTINS: &str = r#"import builtins

import httpx

from pkg import helpers


class ThroughModule:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        builtins.setattr(self, "client", httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class ThroughModuleVars:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        builtins.vars(self)["client"] = httpx.AsyncClient()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Plain:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class ThroughClass(Plain):
    def swap(self) -> None:
        Plain.__delattr__(self, "client")
        Plain.__setattr__(self, "client", httpx.AsyncClient())


class ThroughHelper:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        helpers.setattr(self, "client", httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101
"#;

const HELPERS: &str = r#"def setattr(obj, name, value) -> None:
    print(obj, name, value)
"#;

#[test]
fn a_builtin_called_on_its_module_stores_as_the_builtin() {
    check_marks(
        "qualified_builtins",
        &[
            ("pkg/qualified_builtins.py", QUALIFIED_BUILTINS),
            ("pkg/helpers.py", HELPERS),
        ],
        &["EFF101"],
    );
}

/// A store reading another attribute (`self.active = self.client`) binds what reading it gives
/// once every store is joined: the join over the class's family, here and in another module. A
/// subclass that swaps `client` leaves `active` one candidate: `Extended` binds it to the client
/// `__init__` made, which no swap replaces, so the report on it is right.
const READ_ATTRS: &str = r#"import httpx


class Base:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    def activate(self) -> None:
        self.active = self.client

    async def handle(self) -> None:
        self.active.get("https://example.com")  # EFF101 [heuristic]


class Child(Base):
    def swap(self) -> None:
        self.client = httpx.AsyncClient()


class Alone:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    def activate(self) -> None:
        self.active = self.client

    async def handle(self) -> None:
        self.active.get("https://example.com")  # EFF101


class Extended:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    async def handle(self) -> None:
        self.active.get("https://example.com")  # EFF101 [heuristic]
"#;

const EXTENDING: &str = r#"import httpx

from pkg.read_attrs import Extended


class Swapping(Extended):
    def swap(self) -> None:
        self.client = httpx.AsyncClient()
"#;

/// A store reading another global binds what reading it gives with the stores of other
/// modules joined.
const READ_GLOBALS: &str = r#"import httpx

clients = [httpx.Client()]
active = [httpx.Client()]


def activate() -> None:
    global active
    active = clients[:]


async def handle() -> None:
    for c in active:
        c.get("https://example.com")


kept = [httpx.Client()]
current = [httpx.Client()]


def use_kept() -> None:
    global current
    current = kept[:]


async def handle_kept() -> None:
    for c in current:
        c.get("https://example.com")  # EFF101
"#;

const SWAPS_GLOBALS: &str = r#"import httpx

import pkg.read_globals


def swap() -> None:
    pkg.read_globals.clients = [httpx.AsyncClient()]
"#;

#[test]
fn a_store_reading_a_name_binds_what_every_store_of_that_name_gives() {
    check_marks(
        "read_names",
        &[
            ("pkg/read_attrs.py", READ_ATTRS),
            ("pkg/extending.py", EXTENDING),
            ("pkg/read_globals.py", READ_GLOBALS),
            ("pkg/swaps_globals.py", SWAPS_GLOBALS),
        ],
        &["EFF101"],
    );
}

/// Another module stores into a global through any receiver the inference types as the
/// module: an import in a function, `setattr`, and the module's namespace. A store of the same
/// class keeps the type, and one of another class makes a method call run the method of one of
/// the two classes.
const STORED_INTO: &str = r#"import httpx

local_import = httpx.Client()
by_setattr = httpx.Client()
by_namespace = httpx.Client()
same = httpx.Client()


async def handle() -> None:
    local_import.get("https://example.com")  # EFF101 [heuristic]
    by_setattr.get("https://example.com")  # EFF101 [heuristic]
    by_namespace.get("https://example.com")  # EFF101 [heuristic]
    same.get("https://example.com")  # EFF101
"#;

const STORES_INTO: &str = r#"import httpx

import pkg.stored_into
from pkg import stored_into as cfg


def through_local_import() -> None:
    import pkg.stored_into

    pkg.stored_into.local_import = httpx.AsyncClient()


def through_setattr() -> None:
    setattr(pkg.stored_into, "by_setattr", httpx.AsyncClient())


def through_namespace() -> None:
    vars(cfg)["by_namespace"] = httpx.AsyncClient()
    vars(cfg)["same"] = httpx.Client(timeout=1)
"#;

#[test]
fn another_module_stores_into_a_global_through_any_receiver_of_its_module() {
    check_marks(
        "stored_into",
        &[
            ("pkg/stored_into.py", STORED_INTO),
            ("pkg/stores_into.py", STORES_INTO),
        ],
        &["EFF101"],
    );
}

/// Stores into an instance the inference can type: `self.__dict__ = state` stores any
/// attribute, and so does replacing the namespace through `object.__setattr__`, while runtime
/// `__class__` mutation via `setattr` is outside R1; `super().__setattr__`, an alias of
/// `object.__setattr__`, a `Final` name, and a keyword of the namespace's `update` are named
/// stores; deletions store nothing; a class method's new instance and an annotated parameter are
/// instances of the class.
const RECEIVERS: &str = r#"from typing import Final, Literal

import httpx

_set = object.__setattr__
KEY: Final = "client"


class DictAssign:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def load(self, state) -> None:
        self.__dict__ = state

    async def handle(self) -> None:
        self.client.get("https://example.com")


class FrozenDict:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def load(self, state) -> None:
        object.__setattr__(self, "__dict__", state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class ClassSwap:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def become(self, cls) -> None:
        setattr(self, "__class__", cls)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class ClassSwapLiteral:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def become(self, name: Literal["__class__"], cls) -> None:
        setattr(self, name, cls)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class ClassSwapMixedLiteral:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def become(self, name: Literal["__class__", "other"], value) -> None:
        setattr(self, name, value)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class SuperSetattr:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        super().__setattr__("client", httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class AliasSet:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        _set(self, "client", httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class FinalName:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        setattr(self, KEY, httpx.Client(timeout=1))

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Factory:
    def __init__(self) -> None:
        self.client = httpx.Client()

    @classmethod
    def make_async(cls) -> "Factory":
        inst = cls()
        inst.client = httpx.AsyncClient()
        return inst

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Helper:
    def __init__(self) -> None:
        self.client = httpx.Client()
        use_async(self)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


def use_async(obj: Helper) -> None:
    obj.client = httpx.AsyncClient()


class KeywordUpdate:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self) -> None:
        self.__dict__.update(client=httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Deleted:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.other = httpx.Client()

    def close(self) -> None:
        delattr(self, "other")
        object.__delattr__(self, "other")
        self.__dict__.pop("other", None)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Reset:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


def reset(obj: Reset) -> None:
    obj.client = httpx.Client(timeout=1)
"#;

const ELSEWHERE: &str = r#"import httpx

from pkg.receivers import Reset


class Owner:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


def swap(reset: Reset) -> None:
    reset.client = httpx.Client(timeout=2)
"#;

const OTHER_OWNER: &str = r#"import httpx

from pkg.elsewhere import Owner


def swap(owner: Owner) -> None:
    owner.client = httpx.AsyncClient()
"#;

/// Instances another module keeps in an attribute or a global, which only the stores of that
/// attribute or global type. Those stores go through receivers heki does not type when it
/// reads them (a global, an attribute past the rounds), so a read of the name on any instance
/// is one candidate (`Kept`).
const HELD: &str = r#"import httpx


class Held:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class HeldGlobally:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class HeldPastTheRounds:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Kept:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]
"#;

const KEEPERS: &str = r#"import httpx

from pkg.held import Held, HeldGlobally, Kept


class Holder:
    def __init__(self) -> None:
        self.held = Held()
        self.kept = Kept()

    def swap(self) -> None:
        self.held.client = httpx.AsyncClient()
        self.kept.other = httpx.AsyncClient()


holder = HeldGlobally()


def swap() -> None:
    holder.client = httpx.AsyncClient()
"#;

/// The stores of `__init__` read each attribute the one before binds, past the rounds the types
/// of the module's stores take: the first round's types hold, and they type `self.held`.
const KEEPER_PAST_THE_ROUNDS: &str = r#"import httpx

from pkg.held import HeldPastTheRounds, Kept


class Holder:
    def __init__(self) -> None:
        self.a0 = httpx.Client()
        self.a1 = self.a0
        self.a2 = self.a1
        self.a3 = self.a2
        self.a4 = self.a3
        self.a5 = self.a4
        self.held = HeldPastTheRounds()
        self.kept = Kept()

    def swap(self) -> None:
        self.held.client = httpx.AsyncClient()
        self.kept.other = httpx.AsyncClient()
"#;

// Two projects: past a number of sites, one report names the others.
#[test]
fn stores_into_an_instance_through_any_receiver_the_inference_types() {
    check_marks(
        "receivers",
        &[
            ("pkg/receivers.py", RECEIVERS),
            ("pkg/elsewhere.py", ELSEWHERE),
            ("pkg/other_owner.py", OTHER_OWNER),
        ],
        &["EFF101"],
    );
    check_marks(
        "receivers_held",
        &[
            ("pkg/held.py", HELD),
            ("pkg/keepers.py", KEEPERS),
            ("pkg/keeper_past_the_rounds.py", KEEPER_PAST_THE_ROUNDS),
        ],
        &["EFF101"],
    );
}

/// `__setstate__` restores what an instance held when pickle or copy took the state: unless
/// the family builds the state otherwise (`__reduce__`, a `__getstate__` reading anything but
/// the instance, on one branch or in one of its definitions) or project code calls
/// `__setstate__` itself.
const RESTORED: &str = r#"import sys

import httpx


class Restored:
    __attrs__ = ["client"]

    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    def __getstate__(self):
        return {attr: getattr(self, attr, None) for attr in self.__attrs__}

    def __setstate__(self, state) -> None:
        for attr, value in state.items():
            setattr(self, attr, value)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Namespace:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Reduced:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    def __reduce__(self):
        return (Reduced, (), {"client": httpx.AsyncClient()})

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Built:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {"client": httpx.AsyncClient()}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Transformed:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        for attr, value in state.items():
            setattr(self, attr, wrap(value))

    async def handle(self) -> None:
        self.client.get("https://example.com")


def wrap(value):
    return value


class OwnDict:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    def __getstate__(self):
        if self.client is None:
            return vars(self).copy()
        return self.__dict__.copy()

    def __setstate__(self, state) -> None:
        self.__dict__ = state

    async def handle(self) -> None:
        self.active.get("https://example.com")  # EFF101


class OwnLiteral:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {"client": self.client, "kind": "literal"}
        state["copy"] = self.client
        return state

    def __setstate__(self, state) -> None:
        state = dict(state)
        state.pop("kind", None)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class ReturnsNamespace:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return self.__dict__

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)


class Mixed:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.n = 0

    def __getstate__(self):
        return {"n": self.n + 1, "client": self.client}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Updated:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {"client": self.client}
        state.update(extra())
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Called:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return extra()

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Branched:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        if state.get("version") == 2:
            state = dict(state)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Constant:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        for attr in state:
            setattr(self, attr, 0)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Versioned:
    def __init__(self) -> None:
        self.client = httpx.Client()

    if sys.version_info >= (3, 11):

        def __getstate__(self):
            return self.__dict__.copy()

    else:

        def __getstate__(self):
            return {"client": httpx.AsyncClient()}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Redefined:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {"client": httpx.AsyncClient()}

    def __getstate__(self):  # noqa: F811
        return self.__dict__.copy()

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Unpacked:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {**self.__dict__}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


def extra():
    return {"client": httpx.AsyncClient()}
"#;

const CALLS_SETSTATE: &str = r#"import httpx

from pkg.restored import Restored


def load(target: Restored) -> None:
    target.__setstate__({"client": httpx.AsyncClient()})
"#;

/// Another class's `__setstate__` calling the restore on a value that is not `super()`.
const SETSTATE_CALLS_SETSTATE: &str = r#"import httpx

from pkg.restored import Restored


class Wrapper:
    def __setstate__(self, state) -> None:
        self.inner = Restored()
        self.inner.__setstate__({"client": httpx.AsyncClient()})
"#;

/// The method read and called later, under its name as a string.
const READS_SETSTATE: &str = r#"import httpx

from pkg.restored import Restored


def load(target: Restored) -> None:
    restore = getattr(target, "__setstate__")
    restore({"client": httpx.AsyncClient()})
"#;

/// A class whose `__setstate__` restores its namespace, and whose other method then stores an
/// attribute heki cannot name: a read of its attributes made before that method is visited is
/// read again, so a global copying one is not left with the restored type.
const RESTORED_THEN_UNNAMED: &str = r#"import httpx

copied = httpx.Client()
kept = httpx.Client()


class Unnamed:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    def remember(self) -> None:
        global copied
        copied = self.client

    def configure(self, name, value) -> None:
        self.client.close()
        setattr(self, name, value)


class Restored:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    def remember(self) -> None:
        global kept
        kept = self.client


async def handle() -> None:
    copied.get("https://example.com")


async def handle_kept() -> None:
    kept.get("https://example.com")  # EFF101
"#;

/// The keys of a `__getstate__` state: what it leaves out of the namespace (a deletion, a
/// `pop`, a comprehension filter, a loop that skips a key), what it lists, joined over its
/// `return`s. A state of the instance's own values keeps the restore one of what an instance
/// held, whatever `__setstate__` gives besides. `dict(self.__dict__)` hands the namespace to a
/// call, which may store any attribute in the instance. A copy of the namespace that is handed
/// to a call (`len(state)`), stores a value computed otherwise, or is joined with another dict
/// under its name may hold any value.
const RESTORED_KEYS: &str = r#"import httpx


class DroppedByCopy:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.lock = object()

    def __getstate__(self):
        state = dict(self.__dict__)
        del state["lock"]
        state.pop("cv", None)
        return state

    def __setstate__(self, state) -> None:
        state.setdefault("lock", None)
        state.setdefault(self.key(), None)
        self.__dict__.update(state)

    def key(self) -> str:
        return "cv"

    async def handle(self) -> None:
        self.client.get("https://example.com")


class DroppedByFilter:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if k not in ("lock", "cv")}

    def __setstate__(self, state) -> None:
        for k, v in state.items():
            setattr(self, k, v)
        setattr(self, "n", 0)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class DroppedInLoop:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {}
        for k, v in self.__dict__.items():
            if k == "lock":
                continue
            state[k] = v
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.setdefault("cv", None)
        self.__dict__.update(state)
        self.__dict__.update(n=1)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class FilteredOtherwise:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if not k.startswith("_")}

    def __setstate__(self, state) -> None:
        self.__init__()
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class CopiedAndAdded:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = self.__dict__.copy()
        state["extra"] = len(state)
        return state

    def __setstate__(self, state) -> None:
        type(self).__init__(self)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class CopiedAndStored:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = self.__dict__.copy()
        state["copy"] = self.client
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class CopiedAndReplaced:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = self.__dict__.copy()
        state["client"] = httpx.AsyncClient()
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class RebuiltAfterAnEarlyReturn:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.plain = True
        self.fresh = False

    def __getstate__(self):
        state = self.__dict__.copy()
        if self.plain:
            return state
        if self.fresh:
            state = {"client": httpx.AsyncClient(), "plain": True, "fresh": True}
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class NamedByCall:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {self.key(): self.client}

    def __setstate__(self, state) -> None:
        super().__init__()
        self.__dict__.update(state)

    def key(self) -> str:
        return "client"

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class InitByClass:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if not k.startswith("_")}

    def __setstate__(self, state) -> None:
        InitByClass.__init__(self)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class InitByLoadedMethod:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if not k.startswith("_")}

    def __setstate__(self, state) -> None:
        init = InitByLoadedMethod.__init__
        init(self)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class NoStateParameter:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__() -> None:
        pass

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Joined:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.flag = True

    def __getstate__(self):
        if self.flag:
            return self.__dict__.copy()
        if self.client is None:
            return {k: v for k, v in self.__dict__.items() if k != "lock"}
        return {k: v for k, v in self.__dict__.items() if k != "cv"}

    def __setstate__(self, state) -> None:
        self.__dict__ = state

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class JoinedLists:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        if self.client is None:
            return {"client": self.client}
        return {"client": self.client, "n": 1}

    def __setstate__(self, state) -> None:
        self.n = state.pop("n", 0)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class JoinedMixed:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        if self.client is None:
            return self.__dict__.copy()
        state = {"client": self.client}
        state[self.key()] = None
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    def key(self) -> str:
        return "n"

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class JoinedOpen:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        if self.client is None:
            return self.__dict__
        return {"client": httpx.AsyncClient()}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Raises:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        raise TypeError("not picklable")

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class PoppedByCall:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = dict(self.__dict__)
        state.pop(self.key())
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    def key(self) -> str:
        return "client"

    async def handle(self) -> None:
        self.client.get("https://example.com")


class ListedThenDeleted:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.lock = object()

    def __getstate__(self):
        state = {"client": self.client, "lock": self.lock}
        del state["lock"]
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class HandedOn(ListedThenDeleted):
    def __setstate__(self, state) -> None:
        super().__setstate__(state)


class UpdatedCopy:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = dict(self.__dict__)
        state.update(self.extra())
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    def extra(self) -> dict:
        return {}

    async def handle(self) -> None:
        self.client.get("https://example.com")


class FilteredBeside:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {k: v for k, v in self.__dict__.items() if k != "lock"}
        state["version"] = 2
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101
"#;

/// A `__getstate__` building its state from the instance's own values keeps the restore one of
/// what an instance held, also when it leaves keys out (`dict(self.__dict__)` then `del` or
/// `pop`, a comprehension or a loop filtering the namespace's items) or lists keys; one storing
/// anything else, or popping a key heki cannot read, does not.
/// More `__getstate__` forms (a branch on the state, two filtered loops, values and items heki
/// does not read as the namespace's, a namespace copy with a keyword, a filter against an
/// attribute), and `__setstate__` defaults on copies of the state and a store under one of two
/// names.
const RESTORED_KEYS_MORE: &str = r#"import httpx


def make() -> object:
    return object()


class BranchedOnState:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = self.__dict__.copy()
        if state:
            del state["lock"]
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class TwoLoops:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {}
        for k, v in self.__dict__.items():
            if k != "lock":
                state[k] = v
        for k, v in self.__dict__.items():
            if k not in ("lock", "cv"):
                state[k] = v
        return state

    def __setstate__(self, state) -> None:
        state = dict(state)
        state.setdefault("lock", None)
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class CalledValues:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {}
        for k in self.__dict__:
            state[k] = make()
        return state

    def __setstate__(self, state) -> None:
        kept = state.copy()
        kept.setdefault("lock", None)
        self.__dict__.update(kept)
        for name in ("a", "b"):
            setattr(self, name, 1)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class PairItem:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        pair = (make(), make())
        state = {}
        state[pair[0]] = pair[1]
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class OtherItems:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.extra = {"a": make()}

    def __getstate__(self):
        state = {}
        for k, v in self.extra.items():
            state[k] = v
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class BranchedItem:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        pair = (make(), make()) if make() else (make(), make())
        state = {}
        state[pair[0]] = pair[1]
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class BranchedItems:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        items = self.__dict__.items() if make() else {}.items()
        state = {}
        for k, v in items:
            state[k] = v
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class HeldPairs:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.pairs = [("a", make())]

    def __getstate__(self):
        state = {}
        for k, v in self.pairs:
            state[k] = v
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class NamespaceValues:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {}
        for k, v in self.__dict__.values():
            state[k] = v
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class ItemsWithArgument:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        state = {}
        for k, v in self.__dict__.items(1):
            state[k] = v
        return state

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class DictWithKeyword:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return dict(self.__dict__, client=httpx.AsyncClient())

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class FilteredByAttr:
    skip = "lock"

    def __init__(self) -> None:
        self.client = httpx.Client()

    def __getstate__(self):
        return {k: v for k, v in self.__dict__.items() if k != self.skip}

    def __setstate__(self, state) -> None:
        self.__dict__.update(state)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101
"#;

#[test]
fn getstate_keys_keep_restores_of_what_an_instance_held() {
    // More than ten sites of one call make one report, so the classes go in two projects.
    let (first, joined) = RESTORED_KEYS.split_at(RESTORED_KEYS.find("class Joined:").unwrap());
    check_marks(
        "restored_keys",
        &[("pkg/restored_keys.py", first)],
        &["EFF101"],
    );
    let joined = format!("import httpx\n\n\n{joined}");
    check_marks(
        "restored_keys_joined",
        &[("pkg/restored_keys.py", joined.as_str())],
        &["EFF101"],
    );
    check_marks(
        "restored_keys_more",
        &[("pkg/restored_keys.py", RESTORED_KEYS_MORE)],
        &["EFF101"],
    );
}

#[test]
fn setstate_restores_what_an_instance_held() {
    check_marks("restored", &[("pkg/restored.py", RESTORED)], &["EFF101"]);
    // A direct call may hand `__setstate__` anything, and so may the method read and called
    // later.
    let unmarked = RESTORED.replace("  # EFF101", "");
    for (name, caller) in [
        ("restored_called", CALLS_SETSTATE),
        ("restored_read", READS_SETSTATE),
        ("restored_called_in_setstate", SETSTATE_CALLS_SETSTATE),
    ] {
        check_marks(
            name,
            &[
                ("pkg/restored.py", unmarked.as_str()),
                ("pkg/calls_setstate.py", caller),
            ],
            &["EFF101"],
        );
    }
    check_marks(
        "restored_then_unnamed",
        &[("pkg/restored_then_unnamed.py", RESTORED_THEN_UNNAMED)],
        &["EFF101"],
    );
}

/// A star import binds the names its module's `__all__` lists, when the module fixes it: the
/// module body's stores of other names before it keep their types.
const STAR_EXPORTS: &str = r#"import httpx

listed = httpx.Client()
unlisted = httpx.Client()
in_tuple = httpx.Client()

from pkg.exporting import *  # noqa: E402, F403
from pkg.exporting_tuple import *  # noqa: E402, F403


async def handle() -> None:
    listed.get("https://example.com")
    unlisted.get("https://example.com")  # EFF101
    in_tuple.get("https://example.com")
"#;

const EXPORTING: &str = r#"import httpx

__all__ = ["listed"]

listed = httpx.AsyncClient()
"#;

const EXPORTING_TUPLE: &str = r#"import httpx

__all__ = ("in_tuple",)

in_tuple = httpx.AsyncClient()
"#;

/// An `__all__` bound on some paths only, or a list the module body changes after binding it
/// (`append` in a `try`, `extend`, a call appending to it), does not fix what the star import binds: without `__all__` it binds every
/// public name, and an appended name is exported too.
const EXPORTING_ON_ONE_PATH: &str = r#"import sys

import httpx

if sys.platform == "win32":
    __all__ = ("other",)

other = 1
client = httpx.AsyncClient()
"#;

const EXPORTING_APPENDED: &str = r#"import httpx

__all__ = ["other"]
try:
    import pkg.speedups  # noqa: F401

    __all__.append("client")
except ImportError:
    pass

other = 1
client = httpx.AsyncClient()
"#;

const EXPORTING_EXTENDED: &str = r#"import httpx

__all__ = ["other"]
__all__.extend(["client"])

other = 1
client = httpx.AsyncClient()
"#;

const EXPORTING_HANDED: &str = r#"import httpx

__all__ = ["other"]


def _export(names: list[str]) -> None:
    names.append("client")


_export(__all__)

other = 1
client = httpx.AsyncClient()
"#;

const STAR_ON_ONE_PATH: &str = r#"import httpx

client = httpx.Client()

from pkg.exporting_on_one_path import *  # noqa: E402, F403


async def handle() -> None:
    client.get("https://example.com")
"#;

#[test]
fn a_star_import_rebinds_the_names_its_module_exports() {
    check_marks(
        "star_exports",
        &[
            ("pkg/star_exports.py", STAR_EXPORTS),
            ("pkg/exporting.py", EXPORTING),
            ("pkg/exporting_tuple.py", EXPORTING_TUPLE),
            ("pkg/exporting_on_one_path.py", EXPORTING_ON_ONE_PATH),
            ("pkg/exporting_appended.py", EXPORTING_APPENDED),
            ("pkg/star_on_one_path.py", STAR_ON_ONE_PATH),
            (
                "pkg/star_appended.py",
                STAR_ON_ONE_PATH.replace("on_one_path", "appended").as_str(),
            ),
            ("pkg/exporting_extended.py", EXPORTING_EXTENDED),
            (
                "pkg/star_extended.py",
                STAR_ON_ONE_PATH.replace("on_one_path", "extended").as_str(),
            ),
            ("pkg/exporting_handed.py", EXPORTING_HANDED),
            (
                "pkg/star_handed.py",
                STAR_ON_ONE_PATH.replace("on_one_path", "handed").as_str(),
            ),
        ],
        &["EFF101"],
    );
}

/// A module whose `__all__` is neither a list nor a tuple of string literals has exports heki does
/// not fix (a set makes the star import raise `TypeError`): the star import may rebind every
/// name.
const EXPORTING_SET: &str = r#"import httpx

__all__ = {"listed"}

listed = httpx.AsyncClient()
"#;

const STAR_SET: &str = r#"import httpx

listed = httpx.Client()

from pkg.exporting_set import *  # noqa: E402, F403


async def handle() -> None:
    listed.get("https://example.com")
"#;

/// An attribute declared by a subclass keeps the type its base's stores bind, and a subclass
/// storing attributes under names the code does not give leaves the base's reads unknown.
const FAMILIES: &str = r#"import httpx


class Annotated:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class AnnotatedSub(Annotated):
    client: httpx.Client


class Open:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")


class OpenSub(Open):
    def put(self, name: str) -> None:
        setattr(self, name, httpx.AsyncClient())


class AnnotatedReader:
    def __init__(self, source: Annotated) -> None:
        self.copy = source.client

    async def handle(self) -> None:
        self.copy.get("https://example.com")  # EFF101


class OpenReader:
    def __init__(self, source: Open) -> None:
        self.copy = source.client

    async def handle(self) -> None:
        self.copy.get("https://example.com")
"#;

const FAMILY_BASE: &str = r#"import httpx


class Base:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101
"#;

const FAMILY_SUB: &str = r#"import httpx

from pkg.family_base import Base


class Sub(Base):
    client: httpx.Client
"#;

/// A module storing through a module that re-exports the name binds the re-exporting module's
/// name: the module's own name keeps its type.
const REEXPORTED: &str = r#"import httpx

import pkg.reexporting

shared = httpx.Client()


def swap() -> None:
    pkg.reexporting.shared = httpx.AsyncClient()


async def handle() -> None:
    shared.get("https://example.com")  # EFF101
"#;

const REEXPORTING: &str = r#"from pkg.reexported import shared  # noqa: F401
"#;

#[test]
fn stores_through_families_and_re_exports_keep_what_they_bind() {
    check_marks(
        "store_edges",
        &[
            ("pkg/exporting_set.py", EXPORTING_SET),
            ("pkg/star_set.py", STAR_SET),
            ("pkg/families.py", FAMILIES),
            ("pkg/family_base.py", FAMILY_BASE),
            ("pkg/family_sub.py", FAMILY_SUB),
            ("pkg/reexported.py", REEXPORTED),
            ("pkg/reexporting.py", REEXPORTING),
        ],
        &["EFF101"],
    );
}

/// More spellings of stores and deletions, recognized by the value of the callee: `setattr`
/// through `builtins`, a local alias, an import in the function (also the function's only sign
/// of a store), a closure cell, or names bound on both branches; deletions and namespace reads
/// store nothing; a namespace handed on, merged, updated from keywords or another dict, or
/// written under another method stores any attribute; stores through a union of classes, the
/// module itself, and in place.
const FORMS: &str = r#"import builtins
import collections
from typing import Protocol

import httpx

import pkg.forms


class Spelled:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.items = [httpx.Client()]
        self.pool = [httpx.Client()]

    def through_builtins(self) -> None:
        builtins.setattr(self, "client", httpx.Client(timeout=1))

    def through_local_alias(self) -> None:
        put = setattr
        put(self, "client", httpx.Client(timeout=2))

    def through_import(self) -> None:
        from builtins import setattr as put

        put(self, "client", httpx.Client(timeout=3))

    def through_cell(self) -> None:
        put = setattr

        def inner() -> None:
            put(self, "client", httpx.Client(timeout=4))

        inner()

    def through_branches(self, fast: bool) -> None:
        if fast:
            put = setattr
        else:
            put = setattr
        put(self, "client", httpx.Client(timeout=5))

    def deletions(self, name) -> None:
        delattr(self, name)
        del self.items
        self.__delattr__("items")
        object.__delattr__(self, "items")
        del self.__dict__["items"]
        self.__dict__.clear()
        vars(self).popitem()

    def namespace_reads(self) -> bool:
        vars(self).setdefault("other")
        if self.__dict__:
            return "client" in vars(self)
        return False

    def grow(self) -> None:
        self.items += [httpx.Client()]

    def reset_pool(self) -> None:
        self.pool = collections.deque()

    def grow_pool(self) -> None:
        self.pool += [httpx.Client()]

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]
        for c in self.items:
            c.get("https://example.com")  # EFF101


class ImportedSetattr:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self, client: httpx.AsyncClient) -> None:
        from builtins import setattr as put

        put(self, "client", client)

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


def fill(namespace) -> None:
    namespace.clear()


class HandsOn:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.__dict__.__ior__({"client": httpx.AsyncClient()})

    def state(self):
        return self.__dict__

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Merged:
    def __init__(self, other: dict) -> None:
        self.client = httpx.Client()
        namespace = self.__dict__ if other else other
        namespace["client"] = other

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Passed:
    def __init__(self) -> None:
        self.client = httpx.Client()
        fill(vars(self))

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Keywords:
    def __init__(self, **options) -> None:
        self.client = httpx.Client()
        self.__dict__.update(**options)

    async def handle(self) -> None:
        self.client.get("https://example.com")


class SetItem:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.__dict__.__setitem__("client", httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Unnamed:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def swap(self, name) -> None:
        super().__setattr__(name, httpx.AsyncClient())

    async def handle(self) -> None:
        self.client.get("https://example.com")


class Left:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


class Right:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101 [heuristic]


def swap_either(obj: Left | Right) -> None:
    obj.client = httpx.AsyncClient()


class HasClient(Protocol):
    def ping(self) -> None: ...


def through_protocol(obj: HasClient) -> None:
    obj.client = httpx.AsyncClient()


module_client = httpx.Client()
module_items = [httpx.Client()]
pool = [httpx.Client()]


def rebind_self() -> None:
    pkg.forms.module_client = httpx.AsyncClient()


def grow_self() -> None:
    pkg.forms.module_items += [httpx.Client()]


def grow_pool() -> None:
    global pool
    pool += [httpx.Client()]


async def module_reads() -> None:
    module_client.get("https://example.com")  # EFF101 [heuristic]
    for c in module_items:
        c.get("https://example.com")  # EFF101
    for c in pool:
        c.get("https://example.com")  # EFF101
"#;

/// A store reading another name: the reads of the fixpoint through a property, an annotation,
/// an attribute no `__init__` binds, a base in another module, a class storing names heki
/// cannot name, a store of unknown type, an attribute rebound in place to an `int`, and a global
/// of unknown type. A cycle of stores no value enters leaves the module the first round's types.
const READS: &str = r#"import httpx

from pkg.forms import Left


class WithProperty:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.backup = self.client
        self.typed: httpx.Client = httpx.Client()
        self.copy_of_typed = self.typed
        self.active = self.current

    @property
    def current(self) -> httpx.Client:
        return self.client

    def start(self) -> None:
        self.later = httpx.Client()
        self.after = self.later

    async def handle(self) -> None:
        self.active.get("https://example.com")  # EFF101
        self.copy_of_typed.get("https://example.com")  # EFF101


class Below(Left):
    def swap(self) -> None:
        self.client = httpx.Client(timeout=1)
        self.previous = self.client


class AnyAndRead:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    def load(self, name) -> None:
        setattr(self, name, self.client)

    async def handle(self) -> None:
        self.active.get("https://example.com")


class OpenInit:
    def __init__(self, make) -> None:
        self.client = make()
        self.active = self.client

    async def handle(self) -> None:
        self.active.get("https://example.com")


class Counter:
    def __init__(self) -> None:
        self.count = 0
        self.total = self.count

    def bump(self) -> None:
        self.count += 1
        self.total = self.count


class Wide:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    async def handle(self) -> None:
        self.active.get("https://example.com")


class WideChild(Wide):
    def swap(self, client) -> None:
        self.client = client


def factory():
    return None


unknown = factory()
copied = unknown
"#;

const STORE_CYCLE: &str = r#"class Cycle:
    def __init__(self) -> None:
        self.a = self.b
        self.b = self.a

    async def handle(self) -> None:
        self.a.get("https://example.com")
"#;

/// Modules other modules store into: under names heki cannot read, an attribute a store of the
/// module reads, in place, of the same class, of unknown type, and `None`.
const TARGET_ANY: &str = r#"import httpx

client = httpx.Client()


async def handle() -> None:
    client.get("https://example.com")
"#;

const TARGET_ATTR: &str = r#"import httpx


class Holder:
    def __init__(self) -> None:
        self.client = httpx.Client()
        self.active = self.client

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101
        self.active.get("https://example.com")


class Opaque:
    def __init__(self) -> None:
        self.client = httpx.Client()

    async def handle(self) -> None:
        self.client.get("https://example.com")
"#;

const TARGET_GLOB: &str = r#"import httpx

items = [httpx.Client()]
pool = [httpx.Client()]
shared = httpx.Client()
unknown = httpx.Client()
cleared = httpx.Client()


async def handle() -> None:
    for c in items:
        c.get("https://example.com")  # EFF101
    for c in pool:
        c.get("https://example.com")  # EFF101
    shared.get("https://example.com")  # EFF101
    unknown.get("https://example.com")
    cleared.get("https://example.com")  # EFF101
"#;

const TARGET_SELF_ANY: &str = r#"import httpx

client = httpx.Client()


def configure(name) -> None:
    import pkg.target_self_any

    setattr(pkg.target_self_any, name, client)


async def handle() -> None:
    client.get("https://example.com")
"#;

const STORES_ELSEWHERE: &str = r#"import httpx

import pkg.target_any
import pkg.target_glob
from pkg.target_attr import Holder, Opaque


def unnamed(name, opaque: Opaque) -> None:
    setattr(pkg.target_any, name, httpx.AsyncClient())
    setattr(opaque, name, httpx.AsyncClient())


def same_class(holder: Holder) -> None:
    holder.client = httpx.Client(timeout=1)
    pkg.target_glob.items = [httpx.Client()]
    pkg.target_glob.shared = httpx.Client(timeout=1)


def others(make) -> None:
    pkg.target_glob.items += [httpx.Client()]
    pkg.target_glob.unknown = make()
    pkg.target_glob.cleared = None
"#;

const MORE_ELSEWHERE: &str = r#"import httpx

import pkg.target_glob


def again(make) -> None:
    pkg.target_glob.shared = httpx.Client(timeout=2)
    pkg.target_glob.unknown = make()
    pkg.target_glob.items += [httpx.Client()]
    pkg.target_glob.pool += [httpx.Client()]
"#;

// Two projects: past a number of sites, one report names the others.
#[test]
fn every_spelling_of_a_store_and_every_read_of_one() {
    check_marks(
        "store_forms",
        &[
            ("pkg/forms.py", FORMS),
            ("pkg/reads.py", READS),
            ("pkg/store_cycle.py", STORE_CYCLE),
        ],
        &["EFF101"],
    );
    check_marks(
        "store_targets",
        &[
            ("pkg/target_any.py", TARGET_ANY),
            ("pkg/target_attr.py", TARGET_ATTR),
            ("pkg/target_glob.py", TARGET_GLOB),
            ("pkg/target_self_any.py", TARGET_SELF_ANY),
            ("pkg/stores_elsewhere.py", STORES_ELSEWHERE),
            ("pkg/more_elsewhere.py", MORE_ELSEWHERE),
        ],
        &["EFF101"],
    );
}

const CLASS_LEVEL_DEFS: &str = r#"import time
from collections.abc import Callable
from dataclasses import dataclass

import httpx


class Loud:
    def __init__(self) -> None:
        time.sleep(1)


class Quiet:
    def __init__(self) -> None:
        pass


@dataclass
class _Task:
    run: Callable[[], object] = Loud


@dataclass
class _Kept:
    run: Callable[[], object] = Loud


class Pool:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def get(self):
        return self.client


class Defaulted:
    client = None

    def __init__(self) -> None:
        self.client = httpx.Client()

    def get(self):
        return self.client


class Linked:
    conn = None

    def __init__(self) -> None:
        self.conn = httpx.Client()

    def get(self):
        return self.conn


class Unlinked:
    def __init__(self) -> None:
        self.conn = httpx.Client()

    def get(self):
        return self.conn


ITEMS = (_Task(Quiet), _Kept(Quiet))
"#;

const CLASS_LEVEL_DELETES: &str = r#"from pkg.defs import Defaulted, Pool, _Task


def drop(task: _Task, pool: Pool, other: Defaulted) -> None:
    del task.run
    del pool.client
    del other.client


def drop_any(link) -> None:
    del link.conn
"#;

const CLASS_LEVEL_USES: &str = r#"from pkg.defs import Defaulted, Linked, Pool, Unlinked, _Kept, _Task


async def run_task(task: _Task) -> None:
    task.run()  # EFF101 [heuristic]


async def run_kept(task: _Kept) -> None:
    task.run()


async def fetch(pool: Pool, other: Defaulted) -> None:
    pool.get().get("https://example.com")  # EFF101
    other.get().get("https://example.com")


async def connect(linked: Linked, unlinked: Unlinked) -> None:
    linked.get().get("https://example.com")
    unlinked.get().get("https://example.com")  # EFF101
"#;

/// A read after a deletion of an instance's own attribute finds the class-level binding of the
/// name, or raises: a private dataclass's field deleted in another module joins its default (a
/// class that waits) with what the constructions pass, and a getter's attribute stays the
/// class its `__init__` stores where no class binds the name, but not past a class-level
/// `None`, also where the deletion goes through a receiver of unknown class.
#[test]
fn a_deletion_joins_what_the_class_binds_at_class_level() {
    check_marks(
        "class_level_deletions",
        &[
            ("pkg/defs.py", CLASS_LEVEL_DEFS),
            ("pkg/deletes.py", CLASS_LEVEL_DELETES),
            ("pkg/uses.py", CLASS_LEVEL_USES),
        ],
        &["EFF101"],
    );
}

/// A global changed in place through the module's own object is typed by its name alone: what
/// the changes add joins its type once its stores establish it, also from a method whose
/// stores heki decides with the attributes it reads (`self.client`). An annotated global keeps
/// its declaration.
const SELF_CHANGED: &str = r#"import httpx

import pkg.forms

grown = []
typed: list[httpx.Client] = []


class Grower:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def grow(self) -> None:
        pkg.forms.grown.append(self.client)


def grow_typed() -> None:
    pkg.forms.typed.append(httpx.Client())


async def reads() -> None:
    for c in grown:
        c.get("https://example.com")  # EFF101
    for c in typed:
        c.get("https://example.com")  # EFF101
"#;

#[test]
fn a_global_changed_through_its_module_joins_what_the_changes_add() {
    check_marks(
        "store_self_changed",
        &[("pkg/forms.py", SELF_CHANGED)],
        &["EFF101"],
    );
}

/// A `__setstate__` that also reads an attribute heki is deciding is solved with the stores, and
/// its restores hold the type its `__init__` gave; a base and its subclass, read through
/// one family, are decided together.
const REVIVED: &str = r#"import httpx


class Revived:
    def __init__(self) -> None:
        self.client = httpx.Client()

    def __setstate__(self, state) -> None:
        for attr, value in state.items():
            setattr(self, attr, value)
        self.client.close()

    async def handle(self) -> None:
        self.client.get("https://example.com")  # EFF101


class Open:
    def __init__(self) -> None:
        self.client = httpx.Client()


class OpenSub(Open):
    def put(self, name: str) -> None:
        setattr(self, name, httpx.AsyncClient())


class ReaderOfBase:
    def __init__(self, source: Open) -> None:
        self.copy = source.client

    async def handle(self) -> None:
        self.copy.get("https://example.com")


class ReaderOfSub:
    def __init__(self, source: OpenSub) -> None:
        self.copy = source.client

    async def handle(self) -> None:
        self.copy.get("https://example.com")
"#;

#[test]
fn restores_and_families_are_solved_with_the_stores_they_read() {
    check_marks("revived", &[("pkg/revived.py", REVIVED)], &["EFF101"]);
}

/// A call on a parameter of the class `Client`, and the class `Quiet` whose method of the name
/// does not block.
const MADE_HEAD: &str = r#"import abc
import time
import types


class Client:
    def fetch(self):
        time.sleep(1)


class Quiet:
    def fetch(self):
        pass


async def run(client: Client):
    client.fetch()  # EFF101
"#;

/// A class a call makes (`type(name, bases, namespace)`, a metaclass called by name,
/// `types.new_class`) and a class of a function whose base is a value are subclasses as one of a
/// `class` statement with named bases is: where one finds another method before the class's own,
/// the call has one candidate. One that binds other names, or has only library bases, leaves the
/// report exact.
#[test]
fn a_class_a_call_makes_may_override_the_method_called() {
    const OPEN: &str = "# EFF101 [heuristic]";
    const EXACT: &str = "# EFF101";
    for (name, mark, code) in [
        ("mixin", OPEN, "T = type(\"T\", (Quiet, Client), {})\n"),
        (
            "mixin_last",
            EXACT,
            "T = type(\"T\", (Client, Quiet), {})\n",
        ),
        (
            "display",
            OPEN,
            "T = type(\"T\", (Client,), {\"fetch\": print})\n",
        ),
        (
            "display_other",
            EXACT,
            "T = type(\"T\", (Client,), {\"label\": 1})\n",
        ),
        // heki reads no name of a namespace built before the call.
        (
            "namespace",
            OPEN,
            "names = {}\nnames[\"fetch\"] = print\nT = type(\"T\", (Client,), names)\n",
        ),
        (
            "dict_call",
            OPEN,
            "T = type(\"T\", (Client,), dict(fetch=print))\n",
        ),
        (
            "dict_call_other",
            EXACT,
            "def make(bases):\n    return type(\"T\", bases, dict(label=1))\n",
        ),
        (
            "factory",
            OPEN,
            "def make(base):\n    return type(base.__name__, (base,), {\"fetch\": print})\n",
        ),
        (
            "factory_other",
            EXACT,
            "def make(base):\n    return type(base.__name__, (base,), {\"label\": 1})\n",
        ),
        (
            "type_of_base",
            OPEN,
            "def make(base):\n    return type(base)(\"T\", (base,), {\"fetch\": print})\n",
        ),
        (
            "metaclass",
            OPEN,
            "T = abc.ABCMeta(\"T\", (Quiet, Client), {})\n",
        ),
        (
            "project_metaclass",
            OPEN,
            "class Meta(type):\n    pass\n\n\nT = Meta(\"T\", (Quiet, Client), {})\n",
        ),
        (
            "builtins_type",
            OPEN,
            "import builtins\n\nT = builtins.type(\"T\", (Quiet, Client), {})\n",
        ),
        (
            "builtins_metaclass",
            OPEN,
            "import builtins\n\n\nclass Meta(builtins.type):\n    pass\n\n\nT = Meta(\"T\", (Quiet, Client), {})\n",
        ),
        (
            "unpacked_after",
            OPEN,
            "def make(*bases):\n    return type(\"T\", (Quiet, *bases), {})\n",
        ),
        (
            "unpacked_before",
            OPEN,
            "def make(*mixins):\n    return type(\"T\", (*mixins, Client), {})\n",
        ),
        // The call on a `Loud` runs `Loud.fetch` with the class or without it.
        (
            "mixin_below_the_class",
            EXACT,
            "class Loud(Client):\n    def fetch(self):\n        time.sleep(2)\n\n\ndef make(base):\n    return type(\"T\", (Loud, base), {})\n",
        ),
        // The parameter hides the builtin: no call here makes a class.
        (
            "parameter_named_type",
            EXACT,
            "def fail(path, type=OSError):\n    return type(2, \"missing\", path)\n",
        ),
        (
            "local_named_type",
            EXACT,
            "def fail(path):\n    type = OSError\n    return type(2, \"missing\", path)\n",
        ),
        // Called without a tuple of bases, the class of an object makes an instance.
        (
            "instance_of_the_class",
            EXACT,
            "class Pair:\n    def __init__(self, name, kinds, options):\n        pass\n\n    def swap(self, name, kinds, options):\n        return type(self)(name, kinds, options)\n",
        ),
        // `Pair` is no metaclass: the call makes an instance.
        (
            "plain_class",
            EXACT,
            "class Pair:\n    def __init__(self, name, kinds, options):\n        pass\n\n\nT = Pair(\"T\", (Quiet, Client), {})\n",
        ),
        // A function handed the same arguments makes no class heki knows of.
        (
            "no_metaclass",
            EXACT,
            "def pair(name, kinds, options):\n    return kinds\n\n\nT = pair(\"T\", (Quiet, Client), {})\n",
        ),
        (
            "new_class",
            OPEN,
            "T = types.new_class(\"T\", (Quiet, Client))\n",
        ),
        (
            "new_class_keyword",
            OPEN,
            "T = types.new_class(\"T\", bases=(Quiet, Client))\n",
        ),
        (
            "new_class_body",
            OPEN,
            "T = types.new_class(\"T\", (Client,), {}, lambda names: names.update(fetch=print))\n",
        ),
        (
            "new_class_options",
            OPEN,
            "def make(**options):\n    return types.new_class(\"T\", (Client,), **options)\n",
        ),
        // The base of a class statement is a parameter.
        (
            "statement",
            OPEN,
            "def make(base):\n    class T(base):\n        def fetch(self):\n            pass\n\n    return T\n",
        ),
        (
            "statement_on_a_branch",
            OPEN,
            "def make(base, offline):\n    if offline:\n        class T(base):\n            def fetch(self):\n                pass\n    else:\n        class T(base):\n            pass\n    return T\n",
        ),
        (
            "statement_mixin",
            OPEN,
            "def make(base):\n    class T(Quiet, base):\n        pass\n\n    return T\n",
        ),
        (
            "statement_subclass",
            OPEN,
            "def make(base):\n    class Middle(base):\n        pass\n\n    class T(Middle):\n        def fetch(self):\n            pass\n\n    return T\n",
        ),
        (
            "statement_other",
            EXACT,
            "def make(base):\n    class T(base):\n        def close(self):\n            pass\n\n    return T\n",
        ),
        // No instance of a class of library bases is a `Client`.
        (
            "library",
            EXACT,
            "T = type(\"T\", (types.SimpleNamespace,), {\"fetch\": print})\n",
        ),
        (
            "exception",
            EXACT,
            "T = type(\"T\", (Exception,), {\"fetch\": print})\n",
        ),
    ] {
        let head = MADE_HEAD.replace(EXACT, mark);
        let source = format!("{head}\n\n{code}");
        check_marks(
            &format!("made_class_{name}"),
            &[("pkg/app.py", &source)],
            &["EFF101"],
        );
    }
}

/// Below a base that is a value, a private name counts only where heki reads that a project class
/// binds it: not for a namespace heki cannot read, nor for a library base. A special name of a
/// library base counts, and so does any name of an unread namespace directly below the class.
#[test]
fn a_private_name_before_a_base_that_is_a_value_counts_where_heki_reads_it() {
    let head = "import socketserver\nimport time\n\n\nclass Client:\n    def __enter__(self):\n        time.sleep(1)\n\n    def _start(self):\n        time.sleep(1)\n\n    def start(self):\n        time.sleep(1)\n\n\nclass Mixin(socketserver.BaseRequestHandler):\n    pass\n\n\nclass Closing(socketserver.TCPServer):\n    pass\n\n\nasync def run(client: Client):\n    client.__enter__()  # SPECIAL\n    client._start()  # PRIVATE\n    client.start()  # PUBLIC\n";
    const EXACT: &str = "EFF101";
    const OPEN: &str = "EFF101 [heuristic]";
    for (name, [special, private, public], code) in [
        (
            "unread",
            [OPEN, EXACT, OPEN],
            "def make(base, methods):\n    return type(\"T\", (base,), {**methods})\n",
        ),
        (
            "unread_below",
            [OPEN, OPEN, OPEN],
            "def make(methods):\n    return type(\"T\", (Client,), {**methods})\n",
        ),
        (
            "library",
            [EXACT, EXACT, EXACT],
            "def make(base):\n    class T(Mixin, base):\n        pass\n\n    return T\n",
        ),
        (
            "library_special",
            [OPEN, EXACT, EXACT],
            "def make(base):\n    class T(Closing, base):\n        pass\n\n    return T\n",
        ),
        (
            "read",
            [EXACT, OPEN, EXACT],
            "def make(base):\n    return type(\"T\", (base,), {\"_start\": print})\n",
        ),
        (
            "read_statement",
            [EXACT, OPEN, EXACT],
            "def make(base):\n    class T(base):\n        def _start(self):\n            pass\n\n    return T\n",
        ),
    ] {
        let head = (head.replace("SPECIAL", special)).replace("PRIVATE", private);
        let source = format!("{}\n\n{code}", head.replace("PUBLIC", public));
        let files = [("pkg/app.py", &*source)];
        check_marks(&format!("private_name_{name}"), &files, &["EFF101"]);
    }
}

/// A class only test code makes is no instance the code outside the tests may get; one another
/// module makes is. A method read off an object of the class itself is its own, and the result of
/// a replaced method keeps its report, but not where code stores a method under a computed name on
/// another subclass: heki names no result there, with a made class or without one.
#[test]
fn a_made_class_counts_for_the_code_that_may_meet_it() {
    let made = "from pkg.app import Client, Quiet\n\nT = type(\"T\", (Quiet, Client), {})\n";
    let own = format!("{MADE_HEAD}\n\nasync def own():\n    Client().fetch()  # EFF101\n");
    let open = own.replacen("# EFF101", "# EFF101 [heuristic]", 1);
    let tests = [("pkg/app.py", &*own), ("tests/test_app.py", made)];
    check_marks("made_class_in_tests", &tests, &["EFF101"]);
    let other = [("pkg/app.py", &*open), ("pkg/fake.py", made)];
    check_marks("made_class_elsewhere", &other, &["EFF101"]);
    let maker = format!(
        "{MADE_HEAD}\n\nclass Maker:\n    def build(self):\n        return Client()\n\n\nasync def use(maker: Maker):\n    maker.build().fetch()  # EFF101 [heuristic]\n\n\nT = type(\"T\", (Maker,), {{\"build\": lambda self: Quiet()}})\n"
    );
    check_marks("made_class_result", &[("pkg/app.py", &maker)], &["EFF101"]);
    let stores = "class Timed(Maker):\n    pass\n\n\ndef check(cls, wrap):\n    for name in [\"build\"]:\n        setattr(cls, name, wrap(getattr(cls, name)))\n\n\ncheck(Timed, print)\n";
    let (own, made) = maker.rsplit_once("  # EFF101 [heuristic]").unwrap();
    for (name, made) in [("stores", ""), ("stores_and_made", made)] {
        let source = format!("{own}{made}\n\n{stores}");
        let files = [("pkg/app.py", &*source)];
        check_marks(&format!("made_class_result_{name}"), &files, &["EFF101"]);
    }
}
