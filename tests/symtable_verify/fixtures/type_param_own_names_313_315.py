"""A type parameter binds its name in its own scope: a bound, a default, an annotation, and a
type alias's value read that binding, not a local of the function around the definition of the
same name, nor a module-level class of that name. Parameters around a `TypeVarTuple` and with
defaults (PEP 696) bind theirs the same way."""


class T:
    pass


def g[T: int](x: T) -> T:
    return x


def outer():
    x = []
    T = []

    class C:
        x = int
        type A = x

        def m[T: x](self, a: T) -> T:
            return a

    type Alias[T] = list[T]

    class Box[K, *Ts, V = T]:
        first: K

    class Defaulted[D = x]:
        def run(self, value: D) -> D:
            return value

    return C, Alias, Box, Defaulted
