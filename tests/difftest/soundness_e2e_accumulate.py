#!/usr/bin/env python3
"""End-to-end cases for the accumulation rules `OPT101`, `OPT102`, and `OPT103` (Milestone M8).

`crates/heki/tests/e2e_soundness.rs` pins every function's diagnostics and checks on CPython that
`heki check --fix` (also with the size-dependent rules selected) keeps this script's output
unchanged.
"""
from __future__ import annotations


# ==============================================================================
# OPT101: statement shapes and edits
# ==============================================================================
def trailing_comma(items):
    x = []
    for i in items:
        x = x + [i,]
    return x


def starred(rows):
    x = []
    for row in rows:
        x = x + [*row]
    return x


def one_line_body(items):
    x = []
    for i in items: x = x + [i]  # grow
    return x


def parenthesized(items):
    """Not a plain `x = x + [...]` statement: proven safe, edited by hand."""
    x = []
    for i in items:
        x = (x + [i])
    return x


def parenthesized_operand(items):
    x = []
    for i in items:
        x = (x) + [i]
    return x


def annotated(items):
    x: list = []
    for i in items:
        x: list = x + [i]
    return x


def through_a_temporary(items):
    """`new = x + [i]; x = new` is not the accumulation pattern."""
    x = []
    for i in items:
        new = x + [i]
        x = new
    return x


def walrus_rebinds(items):
    """The right-hand side rebinds `x` (`Disproved`)."""
    x = []
    for i in items:
        x = x + [(x := [i])]
    return x


def rhs_changes_list(items):
    """The right-hand side changes `x` before the concatenation reads it (`Disproved`)."""
    x = [0]
    for i in items:
        x = x + [x.pop(), i]
    return x


def rhs_changes_other(items):
    """The right-hand side changes another list: still proven safe."""
    other = [9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9]
    x = []
    for i in items:
        x = x + [other.pop()]
    return x


def deleted_accumulator(items):
    """`del x` before the read: `x` is unbound there (the loop raises `UnboundLocalError`)."""
    x = []
    for i in items:
        print(x)
        del x
        x = x + [i]
    return x


# ==============================================================================
# OPT102: dict merges and `|`
# ==============================================================================
def merge_exact_dict(items):
    d = {}
    extra = {"a": 1}
    for i in items:
        d = {**d, **extra}
    return d


def merge_unknown_mapping(items, other):
    d = {}
    for i in items:
        d = {**d, **other}
    return d


def merge_constant_keys(items):
    """Builtin keys, and the later entry reads a local name: `update` inserts them alike."""
    d = {}
    for i in range(len(items)):
        j = i + 1
        d = {**d, "lo": i, "hi": j}
    return d


def merge_unknown_values(items):
    """`update` releases the values it replaces in its own order, the copy in the old order."""
    d = {}
    for i in items:
        j = -i
        d = {**d, "lo": i, "hi": j}
    return d


def key_not_simple_text(items):
    d = {}
    for k in range(len(items)):
        d = {**d, (k): 1}
    return d


def constant_key(items):
    d = dict()
    for v in items:
        d = {**d, 0: v}
    return d


def none_key(items):
    """`None` is no kind the analysis tracks: the copy may compare it with keys of any kind."""
    d = {}
    for v in items:
        d = {**d, None: v}
    return d


def parameter_key(items, key):
    d = {}
    for v in items:
        d = {**d, key: v}
    return d


def key_set_by_setdefault(items, key):
    d = {}
    d.setdefault(key, 0)
    for v in items:
        d = {**d, "k": v}
    return d


def keys_left_by_pop_and_clear(items):
    """`.pop` and `.clear` only remove entries: the keys stay `int` values."""
    d = {0: 0, 1: 1}
    d.pop(1)
    d.clear()
    for k in range(len(items)):
        d = {**d, k: 1}
    return d


def keys_copied_and_updated(items):
    """`.copy()` and `.update` of an exact dict keep the `int` keys known."""
    base = {0: 0}
    d = base.copy()
    d.update({1: 1})
    for k in range(len(items)):
        d = {**d, k: 1}
    return d


def key_copied_from_changed_dict(items, key):
    base = {0: 0}
    base[key] = 1
    d = base.copy()
    for k in range(len(items)):
        d = {**d, k: 1}
    return d


def key_updated_from_dict(items, key):
    d = {0: 0}
    d.update({key: 1})
    for k in range(len(items)):
        d = {**d, k: 1}
    return d


def key_stored_through_alias(items, key):
    d = {}
    e = d
    e[key] = 1
    for v in items:
        d = {**d, "k": v}
    return d


def key_merged_in_place(items, key):
    d = {}
    d |= {key: 1}
    for v in items:
        d = d | {"k": v}
    return d


def keys_of_merged_dict(items, key):
    d = {}
    other = {"a": 1}
    other[key] = 2
    for v in items:
        d = {**d, **other}
    return d


def values_of_merged_dict(items):
    d = {}
    other = {"a": 1}
    other["b"] = items
    for v in items:
        d = d | other
    return d


def scalar_values_of_merged_dict(items):
    d = {}
    other = {"a": 1}
    other["b"] = 2.5
    for v in items:
        d = d | other
    return d


def conditional_key(items):
    """`k` is a phi of a phi: still bound on every path."""
    d = {}
    k = "even"
    for v in items:
        if v % 2:
            k = "odd"
        d = {**d, k: v}
    return d


def dict_or(items):
    d = {}
    for k in range(len(items)):
        d = d | {k: 1}
    return d


def set_or_list(items):
    """`set | list` raises `TypeError`: the right operand is a `list`."""
    s = set()
    for g in items:
        s = s | [g]
    return s


def set_or_parenthesized(n):
    s = set()
    for g in range(n):
        s = (s | {g})
    return len(s)


def int_flags(items):
    """`int | int` is not a container merge."""
    flags = 0
    for f in items:
        flags = flags | f
    return flags


def int_or(n):
    """An exact `int` accumulated with `|` is not a container merge."""
    flags = 0
    for i in range(n):
        flags = flags | i
    return flags


def merge_other_first(items):
    """`{**other, **d}`: `Disproved`."""
    found = {}
    for site in items:
        found = {**site, **found}
    return found


def merge_twice(items):
    d = {}
    for k in items:
        d = {**d, k: 1, **d}
    return d


# ==============================================================================
# OPT103: immutable accumulation (diagnostic only)
# ==============================================================================
def bytes_literal_pieces(chunks):
    acc = b""
    for c in chunks:
        acc = acc + b"."
    return acc + bytes(chunks)


def bytes_unknown_pieces(chunks):
    acc = b""
    for c in chunks:
        acc = acc + c
    return acc


def tuple_in_place(items):
    acc = ()
    for c in items:
        acc += (c,)
    return acc


def bytes_plus_str(chunks):
    acc = b""
    for c in chunks:
        acc = acc + "x"
    return acc


def str_accumulation(chunks):
    """Local `str` concatenation is optimized by CPython: not reported."""
    acc = ""
    for c in chunks:
        acc = acc + c
    return acc


def number_accumulation(items):
    acc = 0
    for c in items:
        acc = acc + c
    return acc


def read_in_loop(chunks, log):
    acc = ()
    for c in chunks:
        acc += (c,)
        log(len(acc))
    return acc


def tested_in_loop(chunks):
    acc = b""
    for c in chunks:
        acc = acc + b"-"
        if acc:
            continue
    return acc


def handler_reads(chunks):
    acc = b""
    try:
        for c in chunks:
            acc = acc + b"+"
            int(c)
    except ValueError:
        return acc
    return acc


def few_iterations():
    acc = b""
    for i in range(4):
        acc = acc + b"x"
    return acc


def retry(fetch):
    acc = b""
    for attempt in range(3):
        try:
            return fetch()
        except ValueError:
            acc = acc + b"!"
    return acc


class Report:
    def __init__(self):
        self.s = ""
        self.n = 0

    def render(self, xs):
        for x in xs:
            self.s += f"{x},"
            self.n += 1
        return self.s, self.n


def capped_by_test(chunks):
    """`while len(data) < 10` caps the accumulator: no copy is longer than 10 bytes."""
    data = b""
    it = iter(chunks)
    while len(data) < 10:
        data += next(it, b"0123456789")
    return data


class Item:
    def __init__(self, name):
        self.name = name


def element_attributes(names):
    """Each iteration appends once to another object's attribute."""
    items = [Item(str(n)) for n in names]
    for item in items:
        item.name += "_x"
    return [i.name for i in items]


def comment_after_element(items):
    """The element keeps the line break that ends its comment."""
    x = []
    for i in items:
        x = x + [i  # keep this comment
                 ]
    return x


def comment_before_starred(rows):
    """A comment first: the starred element is still found (`extend`)."""
    x = []
    for row in rows:
        x = x + [  # spread
            *row]
    return x


def merge_with_comment(items):
    d = {}
    extra = {"a": 1}
    for i in items:
        d = {**d, **extra  # keep this comment
             }
    return d


class Collector:
    """`list += tuple` extends the list in place: no copy."""

    def __init__(self):
        self.values = []

    def collect(self, n):
        for i in range(n):
            self.values += (i,)
        return len(self.values)


class Holder:
    pass


def local_holder(n):
    """The attribute starts as a `str` in this function: each `+=` copies it."""
    holder = Holder()
    holder.text = ""
    for _ in range(n):
        holder.text += "-"
    return holder.text


def set_or_built(n):
    """The right operand is built by a call: `|=` inserts its elements in the same order."""
    s = set()
    for g in range(n):
        s = s | set([g, -g])
    return len(s), -1 in s


class Encoder:
    """Bytes and tuple attributes, each assigned a literal of its kind: `+=` copies them."""

    def __init__(self):
        self.data = b""
        self.parts = ()

    def encode(self, n):
        for i in range(n):
            self.data += b"x"
            self.parts += (i,)
        return self.data, self.parts


# ==============================================================================
# OPT102 on a set: `s |= t` grows the set in place, `s | t` builds a new one, and
# the two can iterate in different orders
# ==============================================================================
def set_only_tested(n):
    """`in`, `len`, truthiness, `==` with a set, and `del` never see the order."""
    s = set()
    for g in range(n):
        s = s | {g}
    facts = (len(s), bool(s), not s, s == {0, 1}, s != {2})
    hits = 0
    for p in (0, 3, 7):
        if p in s:
            hits += 1
        if p not in s:
            hits -= 1
    if s:
        hits += 10
    del s
    return facts, hits


def set_tested_in_loop(n):
    """A de-duplicating loop tests the set while it grows."""
    seen = set()
    out = []
    for g in range(n):
        if g % 3 in seen:
            continue
        seen = seen | {g % 3}
        out.append(g)
    return out


def set_two_writes(n):
    """Two accumulations and set operators on exact sets: every value is only tested."""
    s = set()
    for g in range(n):
        if g % 2:
            s = s | {g}
        else:
            s = s | {-g}
        s |= {0}
    both = s & {1, -2}
    return len(s), len(both), 1 in s



def set_of_strings():
    """`str` elements: comparing two runs no code."""
    s = set()
    for name in ("a", "b", "a"):
        s = s | {name}
    return len(s), "a" in s


def set_of_parameter_elements(items):
    """Elements of unknown kinds: `s | t` and `s |= t` probe different tables, so they can
    compare different pairs with `__eq__`."""
    s = set()
    for g in items:
        s = s | {g}
    return len(s)


def set_started_from_parameter(items, n):
    """The loop adds `int` values to a set that starts with elements of unknown kinds."""
    s = set(items)
    for i in range(n):
        s = s | {i}
    return len(s)


def set_given_object_by_add(obj, n):
    """`.add` puts an element of unknown kind into the set before the loop."""
    s = {0}
    s.add(obj)
    for i in range(n):
        s = s | {i}
    return len(s)


def set_given_object_by_update(obj, n):
    """`.update` with two iterables puts an element of unknown kind into the set."""
    s = {0}
    s.update([obj], [1])
    for i in range(n):
        s = s | {i}
    return len(s)


def set_updated_from_scalar_iterables(n):
    """`.update` with two iterables of `str` and `int` elements: comparing two runs no code."""
    s = {0}
    s.update("ab", [1])
    for i in range(n):
        s = s | {i}
    return len(s)


def set_merged_with_changed_operand(obj, n):
    """The right operand gets an element of unknown kind after it is built."""
    t = {0}
    t.add(obj)
    s = set()
    for _ in range(n):
        s = s | t
    return len(s)


class Code(int):
    """An `int` subclass whose `__eq__` runs code."""

    def __eq__(self, other):
        return int(self) == int(other)

    __hash__ = int.__hash__


def set_of_int_subclass(n):
    """Elements built by a subclass of `int`."""
    s = set()
    for i in range(n):
        s = s | {Code(i)}
    return len(s)

def set_returned(items):
    s = set()
    for g in items:
        s = s | {g}
    return s


def set_sorted(items):
    s = set()
    for g in items:
        s = s | {g}
    return sorted(s)


def set_iterated(items):
    s = set()
    for g in items:
        s = s | {g}
    out = []
    for v in s:
        out.append(v)
    return out


def set_counted_by_generator(items):
    s = set()
    for g in items:
        s = s | {g}
    return sum(1 for v in s)


def set_popped(items):
    s = {-1}
    for g in items:
        s = s | {g}
    return s.pop()


def set_appended(items):
    s = set()
    for g in items:
        s = s | {g}
    held = []
    held.append(s)
    return len(held)


def set_stored(items):
    s = set()
    for g in items:
        s = s | {g}
    pair = [s]
    return len(pair)


def set_yielded(items):
    s = set()
    for g in items:
        s = s | {g}
    yield s


def set_formatted(items):
    """A replacement field shows the set's text, in its order."""
    s = set()
    for g in items:
        s = s | {g}
    return f"{s}"


def set_compared_with_parameter(items, other):
    s = set()
    for g in items:
        s = s | {g}
    return s == other


def set_compared_with_a_merge(items, other, flag):
    s = set()
    for g in items:
        s = s | {g}
    t = s if flag else other
    return s == t


def set_combined_with_parameter(items, other):
    s = set()
    for g in items:
        s = s | {g}
    return len(s - other)


def set_combined_then_listed(items):
    s = set()
    for g in items:
        s = s | {g}
    both = s | {100}
    return list(both)


def set_merged_into_another(items):
    s = set()
    for g in items:
        s = s | {g}
    out = set()
    view = out
    out |= s
    return list(view)


def set_copied_then_listed(items):
    s = set()
    for g in items:
        s = s | {g}
    t = s
    return list(t)


def set_subset_test(items):
    s = set()
    for g in items:
        s = s | {g}
    return s <= {1, 2, 3}


def list_after_match_on_parameter(items, n):
    """The sequence pattern takes the length of a parameter, which may run its `__len__`."""
    x = []
    match items:
        case []:
            x = [None]
    for i in range(n):
        x = x + [i]
    return x


def set_matched_by_sequence(n):
    """A set is no sequence: the pattern reads only its type."""
    s = set()
    for i in range(n):
        s = s | {i}
    match s:
        case []:
            return "empty sequence"
    return len(s)


def set_matched_by_class(n):
    s = set()
    for i in range(n):
        s = s | {i}
    match s:
        case set():
            return len(s)
    return None


def set_differenced_with_unknown(items, n):
    """`s - t` may step through `s` and look each element up in `t`."""
    t = set(items)
    s = set()
    for i in range(n):
        s = s | {i}
    return len(s - t)


def set_read_in_handler(items):
    s = set()
    try:
        for g in items:
            s = s | {int(g)}
    except ValueError:
        return sorted(s)
    return len(s)


def run(fn, *args):
    try:
        out = fn(*args)
        return repr(out)
    except Exception as e:  # noqa: BLE001 - the transcript records every outcome
        return f"{type(e).__name__}"


def main() -> int:
    lines = []
    for n in [0, 1, 4, 9]:
        items = list(range(n))
        rows = [[i, -i] for i in items]
        logged = []

        def fetch():
            raise ValueError("no")

        lines += [
            run(trailing_comma, items),
            run(starred, rows),
            run(one_line_body, items),
            run(parenthesized, items),
            run(parenthesized_operand, items),
            run(annotated, items),
            run(through_a_temporary, items),
            run(walrus_rebinds, items),
            run(rhs_changes_list, items),
            run(rhs_changes_other, items),
            run(merge_exact_dict, items),
            run(merge_unknown_mapping, items, {"b": n}),
            run(merge_constant_keys, items),
            run(comment_after_element, items),
            run(comment_before_starred, [items, items]),
            run(merge_with_comment, items),
            run(Collector().collect, n),
            run(local_holder, n),
            run(set_or_built, n),
            run(Encoder().encode, n),
            run(key_not_simple_text, items),
            run(constant_key, items),
            run(none_key, items),
            run(parameter_key, items, "k"),
            run(merge_unknown_values, items),
            run(key_set_by_setdefault, items, "s"),
            run(keys_left_by_pop_and_clear, items),
            run(keys_copied_and_updated, items),
            run(key_copied_from_changed_dict, items, "c"),
            run(key_updated_from_dict, items, "u"),
            run(key_stored_through_alias, items, "e"),
            run(key_merged_in_place, items, "m"),
            run(keys_of_merged_dict, items, "o"),
            run(values_of_merged_dict, items),
            run(scalar_values_of_merged_dict, items),
            run(conditional_key, items),
            run(dict_or, items),
            run(set_or_list, items),
            run(set_or_parenthesized, n),
            run(int_flags, items),
            run(int_or, n),
            run(merge_other_first, [{"k": i} for i in items]),
            run(merge_twice, items),
            run(bytes_literal_pieces, items),
            run(bytes_unknown_pieces, [b"a"] * n),
            run(tuple_in_place, items),
            run(bytes_plus_str, items),
            run(str_accumulation, ["a"] * n),
            run(number_accumulation, items),
            run(read_in_loop, items, logged.append),
            run(tested_in_loop, items),
            run(handler_reads, ["1", "x"][: n % 3]),
            run(few_iterations),
            run(retry, fetch),
            run(Report().render, items),
            run(capped_by_test, [b"ab"] * n),
            run(element_attributes, items),
            run(set_only_tested, n),
            run(set_tested_in_loop, n),
            run(set_two_writes, n),
            run(set_of_strings),
            run(set_of_parameter_elements, items),
            run(set_started_from_parameter, items, n),
            run(set_given_object_by_add, object(), n),
            run(set_given_object_by_update, object(), n),
            run(set_updated_from_scalar_iterables, n),
            run(set_merged_with_changed_operand, object(), n),
            run(set_of_int_subclass, n),
            run(set_returned, items),
            run(set_sorted, items),
            run(set_iterated, items),
            run(set_counted_by_generator, items),
            run(set_popped, items),
            run(set_appended, items),
            run(set_stored, items),
            run(lambda xs: list(set_yielded(xs)), items),
            run(set_formatted, items),
            run(set_compared_with_parameter, items, {0, 1}),
            run(set_compared_with_a_merge, items, {0}, n % 2),
            run(set_combined_with_parameter, items, {1}),
            run(set_combined_then_listed, items),
            run(set_merged_into_another, items),
            run(set_copied_then_listed, items),
            run(set_subset_test, items),
            run(list_after_match_on_parameter, items[: n % 2], n),
            run(set_matched_by_sequence, n),
            run(set_matched_by_class, n),
            run(set_differenced_with_unknown, items, n),
            run(set_read_in_handler, [str(i) for i in items] + ["x"][: n % 2]),
            repr(logged),
        ]
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
