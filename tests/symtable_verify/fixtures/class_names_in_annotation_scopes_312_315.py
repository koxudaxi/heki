"""A name a class body binds, read by the annotation, type-parameter, and type-alias scopes that
see the class's names, is looked up in the class namespace and then in the module's, never in
the function around the class. A `nonlocal` declaration in the class keeps the enclosing name,
and a lambda nested in such a scope does not see the class's names."""

x = int


def outer():
    x = []
    z = []
    w = []

    class C:
        x = str
        nonlocal z
        z = bytes
        global w
        w = float
        y: x

        def method[T: x](self, a: x, b: z, c: w) -> T:
            return a

        type Alias = x
        type Other = z

        class Nested[U](list[x]):
            pass

        lazy: (lambda: x)

    return C, x
