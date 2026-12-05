"""Class-body reads of names the class binds later, deletes, or never binds (Python 3.11-3.15)."""

x = 0


def free_in_class_body(x=1):
    class Free:
        a = x

    return Free


def read_before_class_binding(x=1):
    class Before:
        a = x
        x = 42

    return Before


def read_after_class_delete():
    x = 1

    class Deleted:
        x = 2
        del x
        a = x

    return Deleted, x


def inner_class_skips_outer_class(x):
    class Outer:
        x = 1

        class Inner:
            a = x

    return Outer


def inner_class_before_outer_binding(x):
    class Outer:
        class Inner:
            a = x

        x = 1

    return Outer


class Base:
    def method(self):
        return "base"


def nonlocal_beside_super():
    count = 0

    class Child(Base):
        count = 10

        def method(self):
            nonlocal count
            count += 1
            return super().method(), count

    return Child


def nonlocal_in_nested_function_beside_super():
    calls = []

    class Child(Base):
        def method(self):
            def record():
                nonlocal calls
                calls = [*calls, __class__]

            record()
            return super().method(), calls

    return Child
