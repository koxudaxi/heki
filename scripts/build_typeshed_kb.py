#!/usr/bin/env python3
"""Write `kb/ecosystem/typeshed_stdlib.tsv` and `typeshed_thirdparty.tsv` from typeshed's stubs.

The table gives the Advisory lane the types the stubs declare for the results of calls and for
attribute reads on builtin and standard-library values. It is generated at a pinned
typeshed revision and checked in, so heki has no run-time dependency on typeshed; `--check`
regenerates it and fails when it differs.

`typeshed_thirdparty.tsv` holds the same rows for the libraries of `THIRD_PARTY`, read from
typeshed's `stubs/<distribution>/` beside the standard library: types and signatures only, never
effects, which come from the catalog alone. A `D <namespace> <distribution> <range> <revision>` row
per namespace opens the file, the range being the release the stubs describe (their
`METADATA.toml`); the namespaces' rows follow in that order, each namespace's together, so heki
decodes a namespace's rows only when a lookup first reaches it.

Rows, one per line, tab separated:
- `C <class> <base>...`: the class's method resolution order past itself, each base a type in the
  class's own type parameters (`~0`, `~1`, ...).
- `A <spelling> <canonical>`: another name of a class or function (a re-export, or the definition
  in a private module of a class a public module re-exports).
- `F <fqn> <kind> <result>...`: what a call returns; kind `f` (a module function), `m` (a method),
  `c` (a class or static method). A result of `__getitem__` may start with `i:` (the subscript is
  no slice) or `s:` (a slice); where the overloads of another call give different results, each
  starts with `p<least>-<most>:`, the number of arguments a call passing them all by position
  passes to that overload (`<most>` empty: any number), or with `k:` when the overload requires a
  keyword argument, so that no such call runs it. The results that hold for a call are joined.
- `R <fqn> <type>`: what reading an attribute or a property gives.
- `V <fqn> <type>`: what a module variable holds, by its annotation (`sys.stdout`,
  `os.environ`); a read of the variable is followed once, to the members of that type.
- `M <class> <metaclass>`: the metaclass a definition of the class names (`metaclass=...`), or
  `typing._ProtocolMeta` for a protocol (a class with `Protocol` among its bases), whose instance
  tests may pass classes that do not derive from it.
- `P <fqn> <kind> <name>...`: the positional parameters of a function or method, the receiver of
  an instance or class method left out, in order, with `/` after the positional-only ones; kind as
  for `F`. Definitions (overloads, version branches) taking fewer positions than another take the
  same first ones; a function whose definitions bind one position to different names has no row.

Types: `cls`, `cls[a, b]`, `a|b`, `~N`, `Self`, `type[X]`, `...`, `()`, and `?` for what the stubs
leave open (`Any`, `object`, a function's own type variable). Every `sys.version_info` and
`sys.platform` branch is read and joined, so a row holds on every Python and platform heki runs
for; modules removed before the oldest supported Python are skipped.

`typeshed_skeletons.tsv` holds what the declaration reader needs from a module it does not read:
the standard library's modules and the bundled namespaces' modules, each without its function
bodies, annotations and class members, so that heki reads a library's stubs alone and resolves
the names they take from these modules as it would with typeshed beside them. Each module's
rows follow its `M <module>` row:
- `I <name> <target>...`: what each name the module imports is bound to, in pairs.
- `E <name>...`: the names it re-exports (`import a as a`, `from m import a as a`).
- `L <name>...`: the names its `__all__` lists, when it has one.
- `S <module>...`: the modules it star-imports, in order.
- `K <class> <base>...`: a class and the base expressions of its first definition.
- `F <name>...`, `V <name>...`, `T <name>...`: its functions, annotated variables and type
  variables.
- `Y <name> <value>`: a type alias and the expression it stands for.
Expressions are written as `ast.unparse` gives them, in the scope of their module.
"""

from __future__ import annotations

import argparse
import ast
import hashlib
import io
import sys
import tarfile
import tempfile
import urllib.request
import tomllib
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

import generated_files

TYPESHED_COMMIT = "2e4d4dcf657f82305709bbe3e86bca4d27d4dd46"
TARBALL = f"https://codeload.github.com/python/typeshed/tar.gz/{TYPESHED_COMMIT}"
REPO = Path(__file__).resolve().parent.parent
OUTPUT = REPO / generated_files.TYPESHED_STDLIB
THIRD_PARTY_OUTPUT = REPO / generated_files.TYPESHED_THIRD_PARTY
SKELETONS_OUTPUT = REPO / generated_files.TYPESHED_SKELETONS
# Each bundled namespace, by the directory under typeshed's `stubs/` holding its stubs. A
# distribution's other top-level modules (`distutils` beside `setuptools`) are not bundled.
THIRD_PARTY = {
    "dateutil": "python-dateutil",
    "docutils": "docutils",
    "jsonschema": "jsonschema",
    "openpyxl": "openpyxl",
    "pexpect": "pexpect",
    "reportlab": "reportlab",
    "setuptools": "setuptools",
    "six": "six",
    "tensorflow": "tensorflow",
}
OLDEST_PYTHON = (3, 11)

UNKNOWN = ("?",)
NONE = ("none",)
NEVER = ("never",)
SELF = ("self",)

ANY_NAMES = {"typing.Any", "typing_extensions.Any", "builtins.object"}
NEVER_NAMES = {
    "typing.NoReturn",
    "typing.Never",
    "typing_extensions.NoReturn",
    "typing_extensions.Never",
}
# `X | MaybeNone`: typeshed's `Any` for a value that may be `None` where checking it would burden
# every caller. A call or a read on `None` raises before any code of the member runs, so the
# member found on `X` is the one that runs.
MAYBE_NONE_NAMES = {"_typeshed.MaybeNone"}
SELF_NAMES = {"typing.Self", "typing_extensions.Self"}
STR_NAMES = {"typing.LiteralString", "typing_extensions.LiteralString"}
BOOL_FORMS = {
    "typing.TypeGuard",
    "typing.TypeIs",
    "typing_extensions.TypeGuard",
    "typing_extensions.TypeIs",
}
WRAPPERS = {
    f"{m}.{n}"
    for m in ("typing", "typing_extensions")
    for n in ("Annotated", "ClassVar", "Final", "Required", "NotRequired", "ReadOnly")
}
# The typing modules' variables are the special forms of annotations, which `Converter` reads
# by name; no program calls a method of one.
TYPING_MODULES = {"typing", "typing_extensions"}
TYPE_FORMS = {"builtins.type", "typing.Type", "typing_extensions.Type"}
CALLABLE_FORMS = {
    "typing.Callable",
    "typing_extensions.Callable",
    "collections.abc.Callable",
    "_collections_abc.Callable",
}
TYPING_ALIASES = {
    "List": "builtins.list",
    "Dict": "builtins.dict",
    "Set": "builtins.set",
    "FrozenSet": "builtins.frozenset",
    "Tuple": "builtins.tuple",
    "Type": "builtins.type",
    "DefaultDict": "collections.defaultdict",
    "OrderedDict": "collections.OrderedDict",
    "Counter": "collections.Counter",
    "Deque": "collections.deque",
    "ChainMap": "collections.ChainMap",
    "Text": "builtins.str",
}
TYPEVAR_FACTORIES = {"TypeVar", "ParamSpec", "TypeVarTuple"}
PARAMETRIZERS = {
    "typing.Generic",
    "typing.Protocol",
    "typing_extensions.Generic",
    "typing_extensions.Protocol",
}
SKIPPED_BASES = PARAMETRIZERS | {"builtins.object"}
PROTOCOLS = {"typing.Protocol", "typing_extensions.Protocol"}
# The metaclass of a protocol (PEP 544), which derives from `abc.ABCMeta`.
PROTOCOL_METACLASS = "typing._ProtocolMeta"
# Methods whose result says nothing about the value a call gives: constructors and hooks.
SKIPPED_METHODS = {"__init__", "__new__", "__init_subclass__", "__class_getitem__"}
MAX_ALIAS_DEPTH = 8


@dataclass
class FuncDef:
    node: ast.FunctionDef | ast.AsyncFunctionDef
    kind: str  # "f", "m", "c", or "p" (a property getter)


@dataclass
class ClassInfo:
    module: str
    name: str
    bases: list[ast.expr]
    metaclass: ast.expr | None = None
    methods: dict[str, list[FuncDef]] = field(default_factory=dict)
    attributes: dict[str, list[ast.expr]] = field(default_factory=dict)

    @property
    def fqn(self) -> str:
        return f"{self.module}.{self.name}"


@dataclass
class Module:
    name: str
    is_package: bool
    bindings: dict[str, str] = field(default_factory=dict)
    exported: set[str] = field(default_factory=set)
    all_names: set[str] | None = None
    star_from: list[str] = field(default_factory=list)
    classes: dict[str, ClassInfo] = field(default_factory=dict)
    functions: dict[str, list[FuncDef]] = field(default_factory=dict)
    aliases: dict[str, ast.expr] = field(default_factory=dict)
    typevars: set[str] = field(default_factory=set)
    variables: dict[str, list[ast.expr]] = field(default_factory=dict)

    def defines(self, name: str) -> bool:
        return (
            name in self.classes
            or name in self.functions
            or name in self.aliases
            or name in self.typevars
            or name in self.variables
        )


def supported(versions: dict[str, str], module: str) -> bool:
    parts = module.split(".")
    for i in range(len(parts), 0, -1):
        spec = versions.get(".".join(parts[:i]))
        if spec is None:
            continue
        _, _, newest = spec.partition("-")
        if not newest:
            return True
        major, minor = (int(p) for p in newest.split("."))
        return (major, minor) >= OLDEST_PYTHON
    return False


def read_versions(stdlib: Path) -> dict[str, str]:
    versions = {}
    for line in (stdlib / "VERSIONS").read_text().splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            name, _, spec = line.partition(":")
            versions[name.strip()] = spec.strip()
    return versions


def module_files(root: Path, keep: Callable[[str], bool]) -> list[tuple[str, Path, bool]]:
    """The stub modules under `root` (typeshed's `@tests` left out) whose names `keep` takes.

    A package shadows a module file of its name (`pkg/__init__.pyi` over `pkg.pyi`), as Python's
    import system and type checkers find the module.
    """
    found = []
    for path in sorted(root.rglob("*.pyi")):
        rel = path.relative_to(root)
        if any(p.startswith("@") for p in rel.parts):
            continue
        parts = list(rel.with_suffix("").parts)
        is_package = parts[-1] == "__init__"
        if is_package:
            parts.pop()
        name = ".".join(parts)
        if keep(name):
            found.append((name, path, is_package))
    packages = {name for name, _, is_package in found if is_package}
    return [(name, path, is_package) for name, path, is_package in found if is_package or name not in packages]


def absolute(module: Module, level: int, target: str | None) -> str:
    base = module.name.split(".")
    if level:
        keep = len(base) - level + (1 if module.is_package else 0)
        base = base[:keep]
        return ".".join(base + ([target] if target else []))
    return target or ""


def is_typevar_call(value: ast.expr) -> bool:
    if not isinstance(value, ast.Call):
        return False
    f = value.func
    name = f.id if isinstance(f, ast.Name) else f.attr if isinstance(f, ast.Attribute) else ""
    return name in TYPEVAR_FACTORIES


def is_alias_value(value: ast.expr) -> bool:
    return isinstance(value, (ast.Name, ast.Attribute, ast.Subscript, ast.BinOp))


def decorator_names(node: ast.FunctionDef | ast.AsyncFunctionDef) -> list[str]:
    names = []
    for d in node.decorator_list:
        d = d.func if isinstance(d, ast.Call) else d
        if isinstance(d, ast.Name):
            names.append(d.id)
        elif isinstance(d, ast.Attribute):
            names.append(d.attr)
    return names


def read_module(name: str, path: Path, is_package: bool) -> Module:
    module = Module(name, is_package)
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    collect(module, tree.body, None)
    return module


def collect(module: Module, body: list[ast.stmt], cls: ClassInfo | None) -> None:
    for stmt in body:
        if isinstance(stmt, ast.If):
            # Every version and platform branch: a row holds wherever heki runs.
            collect(module, stmt.body, cls)
            collect(module, stmt.orelse, cls)
        elif isinstance(stmt, (ast.FunctionDef, ast.AsyncFunctionDef)):
            add_function(module, stmt, cls)
        elif isinstance(stmt, ast.ClassDef):
            if cls is None:
                info = module.classes.setdefault(
                    stmt.name, ClassInfo(module.name, stmt.name, list(stmt.bases))
                )
                # A metaclass any definition names may make the class on some Python.
                info.metaclass = info.metaclass or next(
                    (k.value for k in stmt.keywords if k.arg == "metaclass"), None
                )
                collect(module, stmt.body, info)
        elif cls is not None:
            if isinstance(stmt, ast.AnnAssign) and isinstance(stmt.target, ast.Name):
                cls.attributes.setdefault(stmt.target.id, []).append(stmt.annotation)
        elif isinstance(stmt, ast.Import):
            for alias in stmt.names:
                if alias.asname:
                    module.bindings[alias.asname] = alias.name
                    if alias.asname == alias.name:
                        module.exported.add(alias.asname)
                else:
                    top = alias.name.split(".")[0]
                    module.bindings[top] = top
        elif isinstance(stmt, ast.ImportFrom):
            source = absolute(module, stmt.level, stmt.module)
            for alias in stmt.names:
                if alias.name == "*":
                    module.star_from.append(source)
                    continue
                bound = alias.asname or alias.name
                module.bindings[bound] = f"{source}.{alias.name}"
                if alias.asname == alias.name:
                    module.exported.add(bound)
        elif isinstance(stmt, ast.Assign) and len(stmt.targets) == 1:
            target = stmt.targets[0]
            if not isinstance(target, ast.Name):
                continue
            if target.id == "__all__":
                module.all_names = names_in(stmt.value) | (module.all_names or set())
            elif is_typevar_call(stmt.value):
                module.typevars.add(target.id)
            elif is_alias_value(stmt.value):
                module.aliases.setdefault(target.id, stmt.value)
        elif isinstance(stmt, ast.AugAssign) and isinstance(stmt.target, ast.Name):
            if stmt.target.id == "__all__":
                module.all_names = names_in(stmt.value) | (module.all_names or set())
        elif isinstance(stmt, ast.AnnAssign) and isinstance(stmt.target, ast.Name):
            if is_type_alias_annotation(stmt.annotation):
                if stmt.value is not None:
                    module.aliases.setdefault(stmt.target.id, stmt.value)
            elif module.name not in TYPING_MODULES:
                module.variables.setdefault(stmt.target.id, []).append(stmt.annotation)


def names_in(value: ast.expr) -> set[str]:
    if isinstance(value, (ast.List, ast.Tuple)):
        return {e.value for e in value.elts if isinstance(e, ast.Constant)}
    return set()


def is_type_alias_annotation(annotation: ast.expr) -> bool:
    name = (
        annotation.id
        if isinstance(annotation, ast.Name)
        else annotation.attr
        if isinstance(annotation, ast.Attribute)
        else ""
    )
    return name == "TypeAlias"


def add_function(
    module: Module, node: ast.FunctionDef | ast.AsyncFunctionDef, cls: ClassInfo | None
) -> None:
    decorators = decorator_names(node)
    if cls is None:
        module.functions.setdefault(node.name, []).append(FuncDef(node, "f"))
        return
    if "setter" in decorators or "deleter" in decorators:
        return
    if "property" in decorators or "cached_property" in decorators:
        kind = "p"
    elif "classmethod" in decorators or "staticmethod" in decorators:
        kind = "c"
    else:
        kind = "m"
    cls.methods.setdefault(node.name, []).append(FuncDef(node, kind))


class Stubs:
    def __init__(self, modules: dict[str, Module]) -> None:
        self.modules = modules
        self.builtins = modules["builtins"]
        self.typevars = {f"{m.name}.{t}" for m in modules.values() for t in m.typevars}
        self.classes = {c.fqn: c for m in modules.values() for c in m.classes.values()}
        self.functions = {
            f"{m.name}.{n}": defs for m in modules.values() for n, defs in m.functions.items()
        }
        self.variables = {
            f"{m.name}.{n}": annotations
            for m in modules.values()
            for n, annotations in m.variables.items()
        }
        self._definitions: dict[str, str] = {}

    def split(self, fqn: str) -> tuple[Module, str] | None:
        module, _, name = fqn.rpartition(".")
        found = self.modules.get(module)
        return (found, name) if found and name else None

    def definition(self, fqn: str, seen: frozenset[str] = frozenset()) -> str:
        """Where the object `fqn` names is defined, through imports and star imports."""
        if fqn in self._definitions:
            return self._definitions[fqn]
        result = fqn
        found = self.split(fqn)
        if found and fqn not in seen:
            module, name = found
            if not module.defines(name):
                if name in module.bindings:
                    result = self.definition(module.bindings[name], seen | {fqn})
                else:
                    for source in module.star_from:
                        star = self.modules.get(source)
                        if star and self.star_exports(star, name):
                            result = self.definition(f"{source}.{name}", seen | {fqn})
                            break
        self._definitions[fqn] = result
        return result

    def star_exports(self, module: Module, name: str) -> bool:
        if module.all_names is not None:
            return name in module.all_names
        if name.startswith("_"):
            return False
        return module.defines(name) or name in module.exported or bool(module.star_from)

    def resolve(self, module: Module, name: str) -> str | None:
        if module.defines(name):
            return self.definition(f"{module.name}.{name}")
        if name in module.bindings:
            return self.definition(module.bindings[name])
        for source in module.star_from:
            star = self.modules.get(source)
            if star and self.star_exports(star, name):
                return self.definition(f"{source}.{name}")
        if self.builtins.defines(name):
            return f"builtins.{name}"
        return None

    def dotted(self, module: Module, expr: ast.expr) -> str | None:
        if isinstance(expr, ast.Name):
            return self.resolve(module, expr.id)
        if isinstance(expr, ast.Attribute):
            head = self.dotted(module, expr.value)
            return self.definition(f"{head}.{expr.attr}") if head else None
        return None


@dataclass(frozen=True)
class Scope:
    module: Module
    params: tuple[str, ...]
    depth: int = 0


def union(members: list[tuple]) -> tuple:
    flat: list[tuple] = []
    for m in members:
        flat.extend(m[1] if m[0] == "union" else [m])
    if any(m == UNKNOWN for m in flat):
        return UNKNOWN
    had_none = any(m == NONE for m in flat)
    kept = sorted({m for m in flat if m not in (NONE, NEVER)}, key=serialize)
    if not kept:
        return NONE if had_none else NEVER
    return kept[0] if len(kept) == 1 else ("union", tuple(kept))


def serialize(t: tuple) -> str:
    match t:
        case ("?",):
            return "?"
        case ("self",):
            return "Self"
        case ("param", n):
            return f"~{n}"
        case ("lit", text):
            return text
        case ("type", inner):
            return f"type[{serialize(inner)}]"
        case ("union", members):
            return "|".join(serialize(m) for m in members)
        case ("cls", fqn, args):
            return f"{fqn}[{', '.join(serialize(a) for a in args)}]" if args else fqn
    raise ValueError(t)


class Converter:
    def __init__(self, stubs: Stubs, canonical: dict[str, str]) -> None:
        self.stubs = stubs
        self.canonical = canonical

    def cls(self, fqn: str, args: tuple = ()) -> tuple:
        return ("cls", self.canonical.get(fqn, fqn), args)

    def name(self, fqn: str | None, scope: Scope) -> tuple:
        if fqn is None or fqn in ANY_NAMES:
            return UNKNOWN
        if fqn in MAYBE_NONE_NAMES:
            return NONE
        if fqn in self.stubs.typevars:
            return ("param", scope.params.index(fqn)) if fqn in scope.params else UNKNOWN
        if fqn in SELF_NAMES:
            return SELF
        if fqn in NEVER_NAMES:
            return NEVER
        if fqn in STR_NAMES:
            return self.cls("builtins.str")
        if fqn in BOOL_FORMS:
            return self.cls("builtins.bool")
        module, _, last = fqn.rpartition(".")
        if module in ("typing", "typing_extensions") and last in TYPING_ALIASES:
            return self.cls(TYPING_ALIASES[last])
        if fqn in CALLABLE_FORMS:
            return self.cls("collections.abc.Callable")
        found = self.stubs.split(fqn)
        if found and found[1] in found[0].aliases:
            if scope.depth >= MAX_ALIAS_DEPTH:
                return UNKNOWN
            alias_scope = Scope(found[0], (), scope.depth + 1)
            return self.convert(found[0].aliases[found[1]], alias_scope)
        if fqn in self.stubs.classes:
            return self.cls(fqn)
        return UNKNOWN

    def convert(self, expr: ast.expr | None, scope: Scope) -> tuple:
        match expr:
            case None:
                return UNKNOWN
            case ast.Constant(value=None):
                return NONE
            case ast.Constant(value=str() as text):
                try:
                    parsed = ast.parse(text, mode="eval").body
                except SyntaxError:
                    return UNKNOWN
                return self.convert(parsed, scope)
            case ast.Name() | ast.Attribute():
                return self.name(self.stubs.dotted(scope.module, expr), scope)
            case ast.BinOp(op=ast.BitOr()):
                return union([self.convert(expr.left, scope), self.convert(expr.right, scope)])
            case ast.Subscript():
                return self.subscript(expr, scope)
        return UNKNOWN

    def subscript(self, expr: ast.Subscript, scope: Scope) -> tuple:
        head = self.stubs.dotted(scope.module, expr.value)
        items = list(expr.slice.elts) if isinstance(expr.slice, ast.Tuple) else [expr.slice]
        last = head.rpartition(".")[2] if head else ""
        typing_form = bool(head) and head.rpartition(".")[0] in ("typing", "typing_extensions")
        if head is None:
            return UNKNOWN
        if typing_form and last == "Optional":
            return union([self.convert(items[0], scope), NONE])
        if typing_form and last == "Union":
            return union([self.convert(i, scope) for i in items])
        if head in WRAPPERS:
            return self.convert(items[0], scope)
        if typing_form and last == "Literal":
            return union([self.literal(i, scope) for i in items])
        if head in BOOL_FORMS:
            return self.cls("builtins.bool")
        if head in TYPE_FORMS:
            inner = self.convert(items[0], scope)
            return ("type", inner) if inner[0] in ("cls", "self") else UNKNOWN
        if head in CALLABLE_FORMS:
            result = self.argument(items[-1], scope) if len(items) == 2 else UNKNOWN
            return self.cls("collections.abc.Callable", (("lit", "..."), result))
        base = self.name(head, scope)
        if base[0] != "cls":
            return UNKNOWN
        if base[1] == "builtins.tuple":
            if isinstance(expr.slice, ast.Tuple) and not expr.slice.elts:
                return self.cls("builtins.tuple", (("lit", "()"),))
            args = tuple(
                ("lit", "...")
                if isinstance(i, ast.Constant) and i.value is Ellipsis
                else self.argument(i, scope)
                for i in items
            )
            return self.cls("builtins.tuple", args)
        return ("cls", base[1], tuple(self.argument(i, scope) for i in items))

    def argument(self, item: ast.expr, scope: Scope) -> tuple:
        """A type argument: a parameter list (`Callable`'s), `None` and `Never` say nothing."""
        if isinstance(item, ast.List):
            return UNKNOWN
        t = self.convert(item, scope)
        return UNKNOWN if t in (NONE, NEVER) else t

    def literal(self, item: ast.expr, scope: Scope) -> tuple:
        match item:
            case ast.Constant(value=None):
                return NONE
            case ast.Constant(value=bool()):
                return self.cls("builtins.bool")
            case ast.Constant(value=int()):
                return self.cls("builtins.int")
            case ast.Constant(value=str()):
                return self.cls("builtins.str")
            case ast.Constant(value=bytes()):
                return self.cls("builtins.bytes")
            case ast.UnaryOp(operand=ast.Constant(value=int())):
                return self.cls("builtins.int")
            case ast.Attribute():
                enum_class = self.stubs.dotted(scope.module, item.value)
                return self.name(enum_class, scope)
        return UNKNOWN


def typevars_in(stubs: Stubs, module: Module, expr: ast.expr, out: list[str]) -> None:
    for node in ast.walk(expr):
        if isinstance(node, (ast.Name, ast.Attribute)):
            fqn = stubs.dotted(module, node)
            if fqn in stubs.typevars and fqn not in out:
                out.append(fqn)


def class_params(stubs: Stubs, info: ClassInfo) -> tuple[str, ...]:
    module = stubs.modules[info.module]
    for base in info.bases:
        if isinstance(base, ast.Subscript) and stubs.dotted(module, base.value) in PARAMETRIZERS:
            found: list[str] = []
            typevars_in(stubs, module, base.slice, found)
            return tuple(found)
    found = []
    for base in info.bases:
        if isinstance(base, ast.Subscript):
            typevars_in(stubs, module, base.slice, found)
    return tuple(found)


def substitute(t: tuple, env: tuple) -> tuple:
    match t:
        case ("param", n):
            return env[n] if n < len(env) else UNKNOWN
        case ("type", inner):
            return ("type", substitute(inner, env))
        case ("union", members):
            return union([substitute(m, env) for m in members])
        case ("cls", fqn, args):
            return ("cls", fqn, tuple(substitute(a, env) for a in args))
    return t


class Table:
    def __init__(self, stubs: Stubs) -> None:
        self.stubs = stubs
        self.canonical = canonical_names(stubs)
        self.convert = Converter(stubs, self.canonical)
        self.params = {fqn: class_params(stubs, c) for fqn, c in stubs.classes.items()}
        self._bases: dict[str, list[tuple]] = {}
        self._mro: dict[str, list[tuple]] = {}

    def scope(self, info: ClassInfo | None, module: Module) -> Scope:
        return Scope(module, self.params[info.fqn] if info else ())

    def bases(self, info: ClassInfo) -> list[tuple]:
        if info.fqn not in self._bases:
            scope = self.scope(info, self.stubs.modules[info.module])
            found = []
            for expr in info.bases:
                head = expr.value if isinstance(expr, ast.Subscript) else expr
                fqn = self.stubs.dotted(scope.module, head)
                if fqn is None or fqn in SKIPPED_BASES or fqn not in self.stubs.classes:
                    continue
                t = self.convert.convert(expr, scope)
                if t[0] == "cls" and t[1] != info.fqn:
                    found.append(("cls", fqn, t[2]))
            self._bases[info.fqn] = found
        return self._bases[info.fqn]

    def metaclass(self, info: ClassInfo) -> str | None:
        """The metaclass of the class's `M` row."""
        module = self.stubs.modules[info.module]
        if info.metaclass is not None:
            fqn = self.stubs.dotted(module, info.metaclass)
            return self.canonical.get(fqn, fqn) if fqn else None
        heads = (base.value if isinstance(base, ast.Subscript) else base for base in info.bases)
        if any(self.stubs.dotted(module, head) in PROTOCOLS for head in heads):
            return PROTOCOL_METACLASS
        return None

    def mro(self, fqn: str, seen: frozenset[str] = frozenset()) -> list[tuple]:
        """The bases past `fqn` in method resolution order, in `fqn`'s type parameters."""
        if fqn in self._mro:
            return self._mro[fqn]
        if fqn in seen:
            return []
        linear: list[tuple] = []
        for base in self.bases(self.stubs.classes[fqn]):
            env = base[2]
            for entry in [("cls", base[1], tuple(("param", i) for i in range(len(env))))] + self.mro(base[1], seen | {fqn}):
                placed = substitute(entry, env) if env else ("cls", entry[1], ())
                if all(e[1] != placed[1] for e in linear):
                    linear.append(placed)
        self._mro[fqn] = linear
        return linear

    def result(
        self, defs: list[FuncDef], scope: Scope, subscript: bool, called: bool = True
    ) -> list[str]:
        typed = []
        for d in defs:
            t = self.convert.convert(d.node.returns, scope)
            if t == NONE or t == NEVER:
                continue
            text = serialize(union([t]))
            if subscript:
                text = f"{subscript_condition(d, scope, self.convert)}{text}"
            typed.append((d, text))
        # Overloads giving different results are told apart by how many arguments a call
        # passes by position; a subscript's are told apart by its index.
        by_positions = called and not subscript and len({text for _, text in typed}) > 1
        alts = []
        for d, text in typed:
            if by_positions:
                text = f"{positions_condition(d)}{text}"
            if text not in alts:
                alts.append(text)
        if all(a.rpartition(":")[2] == "?" for a in alts):
            return []
        return alts

    def rows(self) -> list[str]:
        out: set[str] = set()
        for spelling, target in self.canonical.items():
            if spelling != target:
                out.add(f"A\t{spelling}\t{target}")
        for alias, target in aliases_of_functions_and_variables(self.stubs).items():
            out.add(f"A\t{alias}\t{target}")
        for fqn, info in self.stubs.classes.items():
            name = self.canonical.get(fqn, fqn)
            mro = [serialize(e) for e in self.mro(fqn)]
            if mro:
                out.add("\t".join(["C", name, *mro]))
            metaclass = self.metaclass(info)
            if metaclass:
                out.add(f"M\t{name}\t{metaclass}")
            scope = self.scope(info, self.stubs.modules[info.module])
            for method, defs in info.methods.items():
                if method in SKIPPED_METHODS:
                    continue
                getters = [d for d in defs if d.kind == "p"]
                if getters:
                    alts = self.result(getters, scope, False, called=False)
                    if alts:
                        out.add(f"R\t{name}.{method}\t{'|'.join(alts)}")
                    continue
                parameters = positional_parameters(defs)
                if parameters is not None:
                    out.add("\t".join(["P", f"{name}.{method}", *parameters]))
                kind = "c" if all(d.kind == "c" for d in defs) else "m"
                alts = self.result(defs, scope, method == "__getitem__")
                if alts:
                    out.add("\t".join(["F", f"{name}.{method}", kind, *alts]))
            for attr, annotations in info.attributes.items():
                t = union([self.convert.convert(a, scope) for a in annotations])
                if t not in (UNKNOWN, NONE, NEVER):
                    out.add(f"R\t{name}.{attr}\t{serialize(t)}")
        for fqn, defs in self.stubs.functions.items():
            parameters = positional_parameters(defs)
            if parameters is not None:
                out.add("\t".join(["P", fqn, *parameters]))
            module = self.stubs.modules[fqn.rpartition(".")[0]]
            alts = self.result(defs, Scope(module, ()), False)
            if alts:
                out.add("\t".join(["F", fqn, "f", *alts]))
        for fqn, annotations in self.stubs.variables.items():
            scope = Scope(self.stubs.modules[fqn.rpartition(".")[0]], ())
            t = union([self.convert.convert(a, scope) for a in annotations])
            if t not in (UNKNOWN, NONE, NEVER):
                out.add(f"V\t{fqn}\t{serialize(t)}")
        return sorted(out)


def positional_parameters(defs: list[FuncDef]) -> list[str] | None:
    """The kind and positional parameters of a `P` row, or `None` when the definitions differ.

    Definitions agree when they are of one kind and each one's parameters start the longest
    one's: an overload taking fewer positions (`getenv(key)`, `getenv(key, default)`) binds
    the ones it takes alike. A parameter positional-only in one of them is positional-only in
    the row. A parameter spelled `__name` (not a dunder) is positional-only, as type checkers
    read the stubs written before PEP 570.
    """
    kinds = set()
    longest: list[str] = []
    positional_only = 0
    for d in defs:
        kind = d.kind if d.kind in ("m", "c") else "f"
        kinds.add(kind)
        args = d.node.args
        params = [a.arg for a in args.posonlyargs + args.args]
        only = len(args.posonlyargs)
        if kind == "m" or "classmethod" in decorator_names(d.node):
            if not params:
                return None
            params = params[1:]
            only = max(only - 1, 0)
        while only < len(params) and is_old_positional_only(params[only]):
            only += 1
        shorter, longer = sorted([params, longest], key=len)
        if longer[: len(shorter)] != shorter:
            return None
        longest = longer
        positional_only = max(positional_only, only)
    if len(kinds) != 1:
        return None
    tokens = [kinds.pop(), *longest[:positional_only]]
    if positional_only:
        tokens.append("/")
    tokens.extend(longest[positional_only:])
    return tokens


def positions_condition(d: FuncDef) -> str:
    """`p<least>-<most>:`, the number of arguments a call passing them all by position passes to
    the definition `d` (the receiver left out); `<most>` is empty when `d` takes `*args`. `k:`
    when `d` requires a keyword-only argument, which no such call passes."""
    args = d.node.args
    if None in args.kw_defaults:
        return "k:"
    params = args.posonlyargs + args.args
    if d.kind == "m" or "classmethod" in decorator_names(d.node):
        params = params[1:]
    least = max(len(params) - len(args.defaults), 0)
    most = "" if args.vararg else str(len(params))
    return f"p{least}-{most}:"


def is_old_positional_only(name: str) -> bool:
    return name.startswith("__") and not name.endswith("__")


def subscript_condition(d: FuncDef, scope: Scope, convert: Converter) -> str:
    """`s:` for an overload of `__getitem__` taking only a slice, `i:` for one taking none."""
    params = d.node.args.posonlyargs + d.node.args.args
    if len(params) < 2:
        return ""
    t = convert.convert(params[1].annotation, scope)
    members = t[1] if t[0] == "union" else (t,)
    slices = [m[0] == "cls" and m[1] == "builtins.slice" for m in members]
    if all(slices):
        return "s:"
    if not any(slices) and t != UNKNOWN:
        return "i:"
    return ""


def public(fqn: str) -> bool:
    return not any(part.startswith("_") for part in fqn.rpartition(".")[0].split("."))


def spellings(stubs: Stubs) -> dict[str, set[str]]:
    """Every exported spelling of each class, function and module variable, by its definition."""
    found: dict[str, set[str]] = {}
    for module in stubs.modules.values():
        names = set(module.exported) | (module.all_names or set())
        for name in names:
            if module.defines(name) or name not in module.bindings:
                continue
            target = stubs.definition(module.bindings[name])
            if target in stubs.classes or target in stubs.functions or target in stubs.variables:
                found.setdefault(target, set()).add(f"{module.name}.{name}")
        for source in module.star_from:
            star = stubs.modules.get(source)
            if star is None:
                continue
            for name in star.all_names or set(star.classes) | set(star.functions) | set(star.variables):
                if name.startswith("_") and star.all_names is None:
                    continue
                target = stubs.definition(f"{source}.{name}")
                if target in stubs.classes or target in stubs.functions or target in stubs.variables:
                    found.setdefault(target, set()).add(f"{module.name}.{name}")
    return found


def preferred(definition: str, names: set[str]) -> str:
    if public(definition):
        return definition
    candidates = sorted((n for n in names if public(n)), key=lambda n: (n.count("."), n))
    return candidates[0] if candidates else definition


def canonical_names(stubs: Stubs) -> dict[str, str]:
    """Each spelling of a class, and the definition, to the spelling the table uses."""
    canonical = {}
    for definition, names in spellings(stubs).items():
        if definition not in stubs.classes:
            continue
        chosen = preferred(definition, names)
        for name in names | {definition}:
            canonical[name] = chosen
    for fqn in stubs.classes:
        canonical.setdefault(fqn, fqn)
    return canonical


def aliases_of_functions_and_variables(stubs: Stubs) -> dict[str, str]:
    found = {}
    for definition, names in spellings(stubs).items():
        if definition in stubs.functions or definition in stubs.variables:
            for name in names - {definition}:
                found[name] = definition
    return found


def read_stdlib(stdlib: Path) -> dict[str, Module]:
    versions = read_versions(stdlib)
    found = module_files(stdlib, lambda name: supported(versions, name))
    return {name: read_module(name, path, is_package) for name, path, is_package in found}


def read_third_party(stubs: Path) -> dict[str, Module]:
    modules = {}
    for namespace, dist in THIRD_PARTY.items():
        for name, path, is_package in module_files(stubs / dist, lambda n: top_level(n) == namespace):
            modules[name] = read_module(name, path, is_package)
    return modules


def top_level(name: str) -> str:
    return name.partition(".")[0]


def version_range(dist: Path) -> str:
    """The releases the stubs of `dist` describe, as a version specifier (`==2.9.*`)."""
    version = tomllib.loads((dist / "METADATA.toml").read_text(encoding="utf-8"))["version"]
    spec = "".join(version.split())
    return spec if not spec[0].isdigit() else f"=={spec}"


def render(stdlib: Path) -> str:
    rows = Table(Stubs(read_stdlib(stdlib))).rows()
    header = [
        f"# Generated by scripts/build_typeshed_kb.py from typeshed {TYPESHED_COMMIT} (stdlib); do not edit.",
        "# Rows and types: the script's docstring.",
    ]
    return "\n".join(header + rows) + "\n"


def render_third_party(typeshed: Path) -> str:
    """The rows keyed under each namespace of `THIRD_PARTY`, read beside the standard library.

    A standard-library class keeps the spelling the standard-library table uses, also where a
    library re-exports it (`six.moves`), so that table answers for its members.
    """
    stdlib = Stubs(read_stdlib(typeshed / "stdlib"))
    stdlib_names = canonical_names(stdlib)
    stubs = Stubs(stdlib.modules | read_third_party(typeshed / "stubs"))
    table = Table(stubs)
    for spelling in list(table.canonical):
        definition = stubs.definition(spelling)
        if definition in stdlib_names:
            table.canonical[spelling] = stdlib_names[definition]
    grouped: dict[str, list[str]] = {namespace: [] for namespace in sorted(THIRD_PARTY)}
    for row in table.rows():
        key = row.split("\t")[1]
        if top_level(key) in grouped:
            grouped[top_level(key)].append(row)
    header = [
        f"# Generated by scripts/build_typeshed_kb.py from typeshed {TYPESHED_COMMIT} (stubs); do not edit.",
        "# Rows and types: the script's docstring.",
    ]
    sources = [
        f"D\t{namespace}\t{THIRD_PARTY[namespace]}\t"
        f"{version_range(typeshed / 'stubs' / THIRD_PARTY[namespace])}\t{TYPESHED_COMMIT}"
        for namespace in grouped
    ]
    rows = [row for namespace_rows in grouped.values() for row in namespace_rows]
    digest = hashlib.sha256("\n".join(sources + rows).encode()).hexdigest()
    header.append(f"# Rows sha256 {digest}: heki keys its caches by this header, not the rows.")
    return "\n".join(header + sources + rows) + "\n"


def skeleton(module: Module) -> list[str]:
    """The rows of `module` in `typeshed_skeletons.tsv`."""
    rows = [f"M\t{module.name}"]
    if module.bindings:
        pairs = [part for name in sorted(module.bindings) for part in (name, module.bindings[name])]
        rows.append("\t".join(["I", *pairs]))
    if module.exported:
        rows.append("\t".join(["E", *sorted(module.exported)]))
    if module.all_names is not None:
        rows.append("\t".join(["L", *sorted(module.all_names)]))
    if module.star_from:
        rows.append("\t".join(["S", *module.star_from]))
    for name in sorted(module.classes):
        rows.append("\t".join(["K", name, *(ast.unparse(base) for base in module.classes[name].bases)]))
    for kind, names in (("F", module.functions), ("V", module.variables), ("T", module.typevars)):
        if names:
            rows.append("\t".join([kind, *sorted(names)]))
    for name in sorted(module.aliases):
        rows.append(f"Y\t{name}\t{ast.unparse(module.aliases[name])}")
    return rows


def render_skeletons(typeshed: Path) -> str:
    """The skeleton of each standard-library module, then of each bundled namespace's modules."""
    modules = [*read_stdlib(typeshed / "stdlib").values(), *read_third_party(typeshed / "stubs").values()]
    header = [
        f"# Generated by scripts/build_typeshed_kb.py from typeshed {TYPESHED_COMMIT} (skeletons); do not edit.",
        "# Rows: the script's docstring.",
    ]
    return "\n".join(header + [row for module in modules for row in skeleton(module)]) + "\n"


def download(into: Path) -> Path:
    wanted = ["/stdlib/", *(f"/stubs/{dist}/" for dist in THIRD_PARTY.values())]
    with urllib.request.urlopen(TARBALL, timeout=120) as response:
        data = response.read()
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        members = [m for m in archive.getmembers() if any(w in f"{m.name}/" for w in wanted)]
        archive.extractall(into, members=members, filter="data")
    return next(into.iterdir())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--typeshed", type=Path, help=f"a typeshed checkout at {TYPESHED_COMMIT}")
    parser.add_argument("--check", action="store_true", help="fail if the table differs")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        typeshed = args.typeshed or download(Path(tmp))
        tables = {
            OUTPUT: render(typeshed / "stdlib"),
            THIRD_PARTY_OUTPUT: render_third_party(typeshed),
            SKELETONS_OUTPUT: render_skeletons(typeshed),
        }
    generated_files.require_listed(REPO, tables)
    stale = [path for path, text in tables.items() if path.read_text(encoding="utf-8") != text] if args.check else []
    for path in stale:
        print(f"{path.relative_to(REPO)} is out of date: run scripts/build_typeshed_kb.py", file=sys.stderr)
    if not args.check:
        for path, text in tables.items():
            path.write_text(text, encoding="utf-8")
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
