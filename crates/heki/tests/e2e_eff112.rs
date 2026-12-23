//! `EFF112` (`set-order-output`) end to end: the iteration order of a set of strings reaching an
//! output (a value returned up to the caller that writes it, through helpers and pass-through
//! functions; a value handed down to a writer; a value written in the function taking the order;
//! a value kept in an attribute of an object and written by another function; a pick; a
//! generator expression; a module constant; a stream; a raised message; one element at a time
//! printed), the writers' sorting switches, and the shapes left silent: a set of other
//! values, a sorted value, an order-free use, a set bounded to one element, one element written
//! per file, `logging` and `warnings`, and a switch heki cannot evaluate; both lowerings of
//! comprehensions (a function of their own before Python 3.12), the opt-in selection, and
//! `heki rule`.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, qualname, target)` of every `EFF112` diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF112")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(path: &str, line: u64, qualname: &str, target: &str) -> (String, u64, String, String) {
    (path.into(), line, qualname.into(), target.into())
}

/// The flows of a set: a set returned by a helper, iterated into a dict another function
/// writes; a set operator with a module constant, formatted through two returns; a pick from an
/// intersection. The shapes left silent: a dict handed on as `**kwargs`, a comparison, a pick
/// bounded to one element, a loop returning a constant, a sorted iteration.
const FLOW: &str = r#"from __future__ import annotations

import json
from pathlib import Path

CONTAINS_KEYWORDS = frozenset({"contains", "minContains", "maxContains"})
CELLS = frozenset({"metavar", "choices"})


def referenced(schema: dict[str, object]) -> set[str]:
    found: set[str] = set()
    for value in schema.values():
        if isinstance(value, dict) and isinstance(ref := value.get("$ref"), str):
            found.add(ref.rsplit("/", 1)[-1])
    return found


def components(schema: dict[str, object], schemas: dict[str, object]) -> dict[str, object]:
    return {name: schemas[name] for name in referenced(schema)}


def write_components(schema: dict[str, object], schemas: dict[str, object], path: Path) -> None:
    path.write_text(json.dumps(components(schema, schemas)), encoding="utf-8")


def sibling_extras(extras: dict[str, object]) -> dict[str, object]:
    keys = CONTAINS_KEYWORDS & extras.keys()
    return {key: extras[key] for key in keys}


def field_text(extras: dict[str, object]) -> str:
    return f"Field(json_schema_extra={sibling_extras(extras)!r})"


def tag_field(name: str, source_name: str, tag_fields: frozenset[str]) -> str | None:
    return next(iter({name, source_name} & tag_fields), None)


def tag_line(name: str, source_name: str, tag_fields: frozenset[str]) -> str:
    return f"    {tag_field(name, source_name, tag_fields)}: Literal['cat']"


def write_model(path: Path, extras: dict[str, object], tag_fields: frozenset[str]) -> None:
    lines = ["class Cat(BaseModel):", tag_line("type_", "type", tag_fields), f"    names: list[str] = {field_text(extras)}"]
    path.write_text("\n".join(lines), encoding="utf-8")


def make_option(**cells: object) -> dict[str, object]:
    return {"metavar": cells.get("metavar"), "choices": cells.get("choices")}


def option(**arguments: object) -> dict[str, object]:
    cells = {name: arguments.pop(name) for name in CELLS & arguments.keys()}
    return make_option(**cells)


def fingerprints_changed(paths: set[str], old: dict[str, int]) -> bool:
    return {path: len(path) for path in paths} != old


def single_format(formats: set[str]) -> str | None:
    if len(formats) > 1:
        return None
    return formats.pop() if formats else None


def write_format(path: Path, formats: set[str]) -> None:
    path.write_text(single_format(formats) or "", encoding="utf-8")


def has_owner(names: set[str], owners: dict[str, str]) -> bool:
    for name in names:
        if name in owners:
            return True
    return False


def write_sorted_components(schema: dict[str, object], schemas: dict[str, object], path: Path) -> None:
    ordered = {name: schemas[name] for name in sorted(referenced(schema))}
    path.write_text(json.dumps(ordered), encoding="utf-8")


def write_option(path: Path, **arguments: object) -> None:
    path.write_text(json.dumps(option(**arguments)), encoding="utf-8")
"#;

/// Messages and picks in one function: no report.
const MESSAGES: &str = r#"from __future__ import annotations


def resolve_profile(profiles: dict[str, str], name: str) -> str:
    visited: set[str] = set()
    while name in profiles:
        if name in visited:
            chain = " -> ".join(visited)
            msg = f"Circular extends detected: {chain} -> {name}"
            raise ValueError(msg)
        visited.add(name)
        name = profiles[name]
    return name


def check_keys(given: dict[str, object], valid: frozenset[str]) -> None:
    invalid = set(given) - valid
    if invalid:
        msg = f"Invalid keys: {invalid}. Valid keys are: {valid}"
        raise ValueError(msg)


def unresolved(refs: dict[str, frozenset[str]]) -> str:
    return ", ".join(f"[class: {path} references: {targets}]" for path, targets in sorted(refs.items()))


def tag_field(name: str, source_name: str, tag_fields: frozenset[str]) -> str | None:
    return next(iter({name, source_name} & tag_fields), None)


def first_owner(names: set[str], owners: dict[str, str]) -> str | None:
    for name in names:
        if name in owners:
            return owners[name]
    return None


def only_kind(kinds: set[str]) -> str | None:
    return kinds.pop() if len(kinds) == 1 else None


def single_format(formats: set[str]) -> str | None:
    if len(formats) > 1:
        return None
    return formats.pop() if formats else None


def sorted_chain(visited: set[str]) -> str:
    return " -> ".join(sorted(visited))


def numbers(values: set[int]) -> str:
    return f"{values}"


def has_owner(names: set[str], owners: dict[str, str]) -> bool:
    for name in names:
        if name in owners:
            return True
    return False
"#;

/// Writers, each with what it writes its argument with.
const WRITERS: &str = r#"import json
import logging
import pprint
import sys
import warnings
from pathlib import Path

import yaml

logger = logging.getLogger(__name__)


def save_json(path: Path, data: object) -> None:
    path.write_text(json.dumps(data))


def save_sorted(path: Path, data: object) -> None:
    path.write_text(json.dumps(data, sort_keys=True))


def save_switched(path: Path, data: object, sort: bool) -> None:
    path.write_text(json.dumps(data, sort_keys=sort))


def save_yaml(path: Path, data: object) -> None:
    path.write_text(yaml.safe_dump(data))


def save_yaml_unsorted(path: Path, data: object) -> None:
    path.write_text(yaml.safe_dump(data, sort_keys=False))


def show(data: object) -> None:
    print(data)


def show_sorted(data: object) -> None:
    pprint.pprint(data)


def show_unsorted(data: object) -> None:
    pprint.pp(data)


def note(data: object) -> None:
    logger.info("data: %s", data)
    warnings.warn(str(data))


def fail(names: list[str]) -> None:
    raise ValueError("unknown: " + ", ".join(names))


def emit(text: str) -> None:
    sys.stdout.write(text)


def fmt(value: object) -> str:
    return f"[{value}]"


class Collector:
    def __init__(self) -> None:
        self.parts: list[str] = []

    def write(self, text: str) -> None:
        self.parts.append(text)


def write_into(manager, text: str) -> None:
    with manager as out:
        out.write(text)
"#;

const SHAPES: &str = r#"from pathlib import Path

from pkg import writers

KINDS = frozenset({"a", "b", "c"})


def names(table: dict[str, int]) -> set[str]:
    return set(table)


def numbers(table: dict[int, str]) -> set[int]:
    return set(table)


def listed(table: dict[str, int]) -> list[str]:
    return list(names(table))


def first(found: set[str]) -> str | None:
    for name in found:
        return name
    return None


def generated(table: dict[str, int]):
    return (name for name in names(table))


def kept_set(table: dict[str, int]) -> set[str]:
    return {name.upper() for name in names(table)}


def ordered(table: dict[str, int]) -> list[str]:
    return sorted(names(table))


def counted(table: dict[str, int]) -> int:
    return len(names(table))


def single(found: set[str]) -> str | None:
    return found.pop() if len(found) == 1 else None


def handed(table: dict[str, int], path: Path) -> None:
    writers.save_json(path, [name for name in names(table)])


def handed_sorted(table: dict[str, int], path: Path) -> None:
    writers.save_sorted(path, {name: 1 for name in names(table)})


def handed_switched(table: dict[str, int], path: Path, sort: bool) -> None:
    writers.save_switched(path, {name: 1 for name in names(table)}, sort)


def handed_yaml(table: dict[str, int], path: Path) -> None:
    writers.save_yaml(path, {name: 1 for name in names(table)})


def handed_yaml_unsorted(table: dict[str, int], path: Path) -> None:
    writers.save_yaml_unsorted(path, {name: 1 for name in names(table)})


def printed(table: dict[str, int]) -> None:
    writers.show(listed(table))


def pretty(table: dict[str, int]) -> None:
    writers.show_sorted({name: 1 for name in names(table)})


def pretty_unsorted(table: dict[str, int]) -> None:
    writers.show_unsorted({name: 1 for name in names(table)})


def logged(table: dict[str, int]) -> None:
    writers.note(listed(table))


def raised(table: dict[str, int]) -> None:
    writers.fail(listed(table))


def emitted(table: dict[str, int]) -> None:
    writers.emit(", ".join(names(table)))


def picked(table: dict[str, int], path: Path) -> None:
    path.write_text(first(names(table)) or "")


def joined(table: dict[str, int], path: Path) -> None:
    path.write_text("".join(generated(table)))


def formatted(table: dict[str, int], path: Path) -> None:
    path.write_text(writers.fmt(listed(table)))


def kinds(path: Path) -> None:
    writers.save_json(path, list(KINDS))


def ints(table: dict[int, str], path: Path) -> None:
    writers.save_json(path, [n for n in numbers(table)])


def from_set(table: dict[str, int], path: Path) -> None:
    writers.save_json(path, sorted(kept_set(table)))


def sorted_out(table: dict[str, int], path: Path) -> None:
    writers.save_json(path, ordered(table))


def count_out(table: dict[str, int], path: Path) -> None:
    writers.save_json(path, counted(table))


def single_out(table: dict[str, int], path: Path) -> None:
    path.write_text(single(names(table)) or "")


def local_only(table: dict[str, int], path: Path) -> None:
    path.write_text(", ".join(names(table)))


def per_file(table: dict[str, int], root: Path) -> None:
    for name in names(table):
        (root / name).write_text(writers.fmt(name))


def per_line(table: dict[str, int]) -> None:
    for name in names(table):
        writers.show(name)


def per_file_helper(table: dict[str, int], root: Path) -> None:
    for name in names(table):
        writers.save_json(root / name, name)


def streamed(table: dict[str, int], path: Path) -> None:
    with open(path, "w") as out:
        for name in names(table):
            out.write(name)


def stream_helper(out, table: dict[str, int]) -> None:
    out.write(", ".join(listed(table)))
"#;

/// The other ways a set gets its order taken, the stream writers, the module constants, and
/// the tests of a set's length.
const MORE: &str = r##"from pathlib import Path

from pkg import writers
from pkg.shapes import KINDS, listed, names

MODES = {"r", "w"}
OTHER = frozenset(sorted(["a", "b"]))
LEVEL = 1
LEVEL = 2


def described(table: dict[str, int]) -> str:
    return f"{names(table)}"


def write_described(table: dict[str, int], path: Path) -> None:
    path.write_text(described(table))


def popped(table: dict[str, int]) -> str:
    return names(table).pop()


def write_popped(table: dict[str, int], path: Path) -> None:
    path.write_text(popped(table))


def tagged(items: list[str]) -> list[str]:
    found = {f"#{item}" for item in items}
    return [tag for tag in found]


def write_tagged(items: list[str], path: Path) -> None:
    writers.save_json(path, tagged(items))


def keyed(table: dict[str, int], ids: set[int], path: Path) -> None:
    writers.save_json(path, [key for key in table.keys() & ids])


def either(table: dict[str, int], flag: bool, path: Path) -> None:
    found = names(table) if flag else set()
    writers.save_json(path, list(found))


def paired(pairs: set[tuple[str, str]], path: Path) -> None:
    writers.save_json(path, [p for p in pairs])


def tabled(table: dict[str, int], path: Path) -> None:
    writers.save_json(path, {"names": list(names(table))})


def save_lines(path: Path, lines: list[str]) -> None:
    with open(path, "w") as out:
        out.write("\n".join(lines))


def save_raw(path: Path, text: str) -> None:
    out = open(path, "w")
    out.write(text)


def lines_out(table: dict[str, int], path: Path) -> None:
    save_lines(path, listed(table))


def raw_out(table: dict[str, int], path: Path) -> None:
    save_raw(path, ", ".join(listed(table)))


def chained(table: dict[str, int], path: Path) -> None:
    writers.save_json(path, [n for n in (names(table) & KINDS) | KINDS])


def literal_set(path: Path) -> None:
    writers.save_json(path, list(frozenset(["x", "y"])))


def modes(path: Path) -> None:
    writers.save_json(path, list(MODES))


def other(path: Path) -> None:
    writers.save_json(path, list(OTHER))


def below_two(found: set[str]) -> str | None:
    if len(found) < 2:
        return found.pop() if found else None
    return None


def two_at_most(found: set[str]) -> str | None:
    if 2 <= len(found):
        return None
    return found.pop() if found else None


def at_least_two(found: set[str]) -> str | None:
    if len(found) >= 2:
        return None
    return found.pop() if found else None


def same_sets(found: set[str], other: set[str]) -> str | None:
    if found == other:
        return found.pop() if found else None
    return None


def bounded_out(found: set[str], path: Path) -> None:
    path.write_text((below_two(found) or "") + (two_at_most(found) or "") + (at_least_two(found) or ""))


def unbounded_out(found: set[str], other: set[str], path: Path) -> None:
    path.write_text(same_sets(found, other) or "")


def maybe_names(flag: bool) -> list[str]:
    found = {"a", "b"} if flag else {"c", "d"}
    return [n for n in found]


def maybe_out(flag: bool, path: Path) -> None:
    writers.save_json(path, maybe_names(flag))


def lengths(items: list[str], path: Path) -> None:
    writers.save_json(path, [n for n in {len(item) for item in items}])


def popped_after(found: set[str]) -> str:
    if len(found) > 1:
        print("many")
    return found.pop()


def at_most(found: set[str]) -> str | None:
    if len(found) <= 1:
        return found.pop() if found else None
    return None


def exactly_one(found: set[str]) -> str | None:
    if len(found) != 1:
        return None
    return found.pop()


def above_five(found: set[str]) -> str | None:
    if len(found) > 5:
        return None
    return found.pop() if found else None


def under_two(found: set[str]) -> str | None:
    if 2 > len(found):
        return found.pop() if found else None
    return None


def over_one(found: set[str]) -> str | None:
    if 1 < len(found):
        return None
    return found.pop() if found else None


def picks_out(found: set[str], path: Path) -> None:
    path.write_text(popped_after(found) + (at_most(found) or "") + (exactly_one(found) or ""))
    path.write_text((under_two(found) or "") + (over_one(found) or ""))


def above_five_out(found: set[str], path: Path) -> None:
    path.write_text(above_five(found) or "")


def collected(table: dict[str, int]) -> list[str]:
    buf = writers.Collector()
    buf.write(", ".join(listed(table)))
    return buf.parts


def variadic(pairs: set[tuple[str, ...]], path: Path) -> None:
    writers.save_json(path, [p for p in pairs])


def limited(found: set[str], count: int) -> str | None:
    if len(found) > count:
        return None
    return found.pop() if found else None


def equal_one(found: set[str]) -> str | None:
    if 1 == len(found):
        return found.pop()
    return None


def at_most_two(found: set[str]) -> str | None:
    if 2 >= len(found):
        return found.pop() if found else None
    return None


def bounds_out(found: set[str], count: int, path: Path) -> None:
    path.write_text((limited(found, count) or "") + (equal_one(found) or ""))
    path.write_text(at_most_two(found) or "")


def bare_tuples(pairs: set[tuple], path: Path) -> None:
    writers.save_json(path, [p for p in pairs])


def tags_either(items: list[str], flag: bool, path: Path) -> None:
    found = {f"#{item}" for item in items} if flag else set()
    writers.save_json(path, [t for t in found])


def tags_kept(items: list[str], path: Path) -> set[str]:
    found = {f"#{item}" for item in items}
    writers.save_json(path, [t for t in found])
    return found


NUMBERS = {1, 2}


def numbers_out(path: Path) -> None:
    writers.save_json(path, list(NUMBERS))
"##;

/// Shapes that keep or lose the order on the way: a raise for one element at a time (also of
/// text made from it), a mapping read back by key, a key read before and stored again, a set
/// filled with the order, a method of an unknown receiver, a sequence of at most one element
/// (also by a test inside `or` / `and`), and `|` of two mappings; and what stays reported, text
/// built element by element in a loop and a set operator on two mappings' key views among it.
const NARROWED: &str = r#"import json
import sys

FLAGS = {"draft", "hidden", "pinned"}
NAMES = {"lat", "latitude", "LAT"}


def require(name):
    if not name.isidentifier():
        raise ValueError(f"not an identifier: {name}")
    return name


def check_all(names: set[str]):
    for name in names:
        require(name)


def message_of_all(names: set[str]):
    raise ValueError("unknown: " + ", ".join(names))


def normalized(fields: dict) -> dict:
    for flag in FLAGS:
        if isinstance(fields.get(flag), str):
            fields[flag] = fields[flag].lower() == "true"
    return fields


def emit(fields: dict) -> None:
    print(json.dumps(normalized(fields)))


def counts(paths: set[str]) -> dict[str, int]:
    found = {}
    for path in paths:
        found[path] = len(path)
    return found


def show_counts(paths: set[str]) -> None:
    summary = counts(paths)
    for path in sorted(summary):
        print(f"{path}: {summary[path]}")


def show_all_counts(paths: set[str]) -> None:
    print(json.dumps(counts(paths)))


def scan(paths: set[str]):
    seen = set()
    seen.update(p.upper() for p in paths)
    return len(paths), seen


def report_scan(paths: set[str]) -> None:
    n, seen = scan(paths)
    print(f"scanned={n} seen={len(seen)}")


def widen(data, names: set[str]):
    for name in names:
        data.insert(0, name)
    return data


def show_widened(data, names: set[str]) -> None:
    sys.stdout.write(str(widen(data, names)))


def gather(names: set[str]):
    out = []
    for name in names:
        out.insert(0, name)
    return out


def show_gathered(names: set[str]) -> None:
    print(gather(names))


def only(names: set[str]) -> str:
    rest = list(names - {"x"})
    if len(rest) > 1:
        return "several"
    return rest[0]


def show_only(names: set[str]) -> None:
    print(only(names))


def first(names: set[str]) -> str:
    rest = list(names)
    return rest[0]


def show_first(names: set[str]) -> None:
    print(first(names))


def column(columns: list[str]) -> str:
    for c in NAMES:
        if c in columns:
            return c
    return ""


def show_column(columns: list[str]) -> None:
    print(json.dumps({"lat": column(columns)}))


def by_comprehension(paths: set[str]) -> None:
    summary = {p: len(p) for p in paths}
    for path in sorted(summary):
        print(f"{path}: {summary[path]}")


def by_dict_call(paths: set[str]) -> dict:
    found = dict()
    for path in paths:
        found[path] = 0
    return found


def show_by_dict_call(paths: set[str]) -> None:
    summary = by_dict_call(paths)
    for path in sorted(summary):
        print(summary[path])


def by_key(table, key: str) -> str:
    return table[key]


def ordered_keys(paths: set[str]) -> list[str]:
    return [p for p in paths]


def show_by_key(paths: set[str]) -> None:
    print(by_key(ordered_keys(paths), "a"))


def into_listed(names: set[str], seed: list[str]):
    out = [s for s in seed]
    for name in names:
        out.insert(0, name)
    return out


def show_into_listed(names: set[str]) -> None:
    print(into_listed(names, []))


def into_typed(names: set[str], out: list[str]):
    for name in names:
        out.insert(0, name)
    return out


def show_into_typed(names: set[str]) -> None:
    print(into_typed(names, []))


def into_mapping(names: set[str]):
    out = dict()
    for name in names:
        out.setdefault(name, 0)
    return out


def show_into_mapping(names: set[str]) -> None:
    print(into_mapping(names))


def rewritten_later(fields: dict, names: set[str]) -> dict:
    for name in names:
        value = fields[name]
        if value:
            fields[name] = str(value)
    return fields


def show_rewritten_later(fields: dict, names: set[str]) -> None:
    print(json.dumps(rewritten_later(fields, names)))


def stored_after_other_read(fields: dict, other: dict, names: set[str]) -> dict:
    for name in names:
        fields[name] = other[name]
    return fields


def show_stored_after_other_read(fields: dict, other: dict, names: set[str]) -> None:
    print(json.dumps(stored_after_other_read(fields, other, names)))


def read_on_one_side(fields: dict, names: set[str], flag: bool) -> dict:
    for name in names:
        if flag:
            print(fields[name])
        fields[name] = 1
    return fields


def show_read_on_one_side(fields: dict, names: set[str], flag: bool) -> None:
    print(json.dumps(read_on_one_side(fields, names, flag)))


def check_formatted(names: set[str]):
    for name in names:
        require(f"pkg.{name}")


def joined_by_hand(names: set[str]) -> str:
    text = ""
    for name in names:
        text += name + ","
    return text


def show_joined_by_hand(names: set[str]) -> None:
    print(joined_by_hand(names))


def formatted_by_hand(names: set[str]) -> str:
    text = ""
    for name in names:
        text = f"{text}{name};"
    return text


def show_formatted_by_hand(names: set[str]) -> None:
    print(formatted_by_hand(names))


def show_line(line: str) -> None:
    print(line)


def show_each(names: set[str]) -> None:
    for name in names:
        show_line(f"- {name}")


def merged(a: dict[str, int], b: dict[str, int]) -> list[str]:
    return list(a | b)


def show_merged(a: dict[str, int], b: dict[str, int]) -> None:
    print(merged(a, b))


def added(a: dict[str, int], b: dict[str, int]) -> list[str]:
    return list(a.keys() - b.keys())


def show_added(a: dict[str, int], b: dict[str, int]) -> None:
    print(added(a, b))


def single_or(paths: set[str], flag: bool) -> str:
    if len(paths) != 1 or flag:
        return ""
    return next(iter(paths))


def single_and(paths: set[str], flag: bool) -> str:
    if flag and len(paths) == 1:
        return next(iter(paths))
    return ""


def either_side(paths: set[str], flag: bool) -> str:
    if flag or len(paths) == 1:
        return next(iter(paths))
    return ""


def show_single(paths: set[str], flag: bool) -> None:
    print(json.dumps([single_or(paths, flag), single_and(paths, flag)]))
    print(json.dumps(either_side(paths, flag)))


def single_of_many(paths: set[str], count: int, flag: bool) -> str:
    if count > 2 or not flag or len(paths) != 1:
        return ""
    return next(iter(paths))


def show_single_of_many(paths: set[str], count: int, flag: bool) -> None:
    print(single_of_many(paths, count, flag))
"#;

/// Template strings (PEP 750): a template holds the values of its replacement fields, and its
/// `repr` shows them in order, so a template built from a set's order carries it, returned up or
/// handed down to a writer, also from a template nested in another, and
/// `string.templatelib.convert` keeps it as `repr` does. A sorted value in a template is silent.
const TEMPLATES: &str = r#"from string.templatelib import Template, convert


def listed(names: set[str]) -> Template:
    return t"names={[name for name in names]}"


def show_listed(names: set[str]) -> None:
    print(listed(names))


def show(template: Template) -> None:
    print(template)


def show_handed(names: set[str]) -> None:
    show(t"{list(names)}")


def converted(names: set[str]) -> str:
    return convert(list(names), "r")


def show_converted(names: set[str]) -> None:
    print(converted(names))


def nested(names: set[str], other: set[str]) -> Template:
    return t"{sorted(other)} {t'inner={list(names)}'}"


def show_nested(names: set[str], other: set[str]) -> None:
    print(nested(names, other))


def sorted_listed(names: set[str]) -> Template:
    return t"names={sorted(names)}"


def show_sorted(names: set[str]) -> None:
    print(sorted_listed(names))
"#;

fn project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/flow.py", FLOW)
        .write("pkg/messages.py", MESSAGES)
        .write("pkg/writers.py", WRITERS)
        .write("pkg/shapes.py", SHAPES)
        .write("pkg/more.py", MORE)
        .write("pkg/narrowed.py", NARROWED);
    p
}

fn expected() -> Vec<(String, u64, String, String)> {
    vec![
        d(
            "pkg/flow.py",
            23,
            "write_components",
            "components->json.dumps",
        ),
        d(
            "pkg/flow.py",
            44,
            "write_model",
            "tag_field->pathlib.Path.write_text",
        ),
        d(
            "pkg/flow.py",
            44,
            "write_model",
            "sibling_extras->pathlib.Path.write_text",
        ),
        d(
            "pkg/more.py",
            17,
            "write_described",
            "described->pathlib.Path.write_text",
        ),
        d(
            "pkg/more.py",
            25,
            "write_popped",
            "popped->pathlib.Path.write_text",
        ),
        d("pkg/more.py", 34, "write_tagged", "tagged->json.dumps"),
        d("pkg/more.py", 38, "keyed", "keyed->json.dumps"),
        d("pkg/more.py", 43, "either", "either->json.dumps"),
        d("pkg/more.py", 47, "paired", "paired->json.dumps"),
        d("pkg/more.py", 51, "tabled", "tabled->json.dumps"),
        d("pkg/more.py", 65, "lines_out", "listed->open().write"),
        d("pkg/more.py", 69, "raw_out", "listed->open().write"),
        d("pkg/more.py", 73, "chained", "chained->json.dumps"),
        d("pkg/more.py", 77, "literal_set", "literal_set->json.dumps"),
        d("pkg/more.py", 81, "modes", "modes->json.dumps"),
        d("pkg/more.py", 85, "other", "other->json.dumps"),
        d(
            "pkg/more.py",
            117,
            "unbounded_out",
            "same_sets->pathlib.Path.write_text",
        ),
        d("pkg/more.py", 126, "maybe_out", "maybe_names->json.dumps"),
        d(
            "pkg/more.py",
            170,
            "picks_out",
            "popped_after->pathlib.Path.write_text",
        ),
        d(
            "pkg/more.py",
            175,
            "above_five_out",
            "above_five->pathlib.Path.write_text",
        ),
        d("pkg/more.py", 185, "variadic", "variadic->json.dumps"),
        d(
            "pkg/more.py",
            207,
            "bounds_out",
            "limited->pathlib.Path.write_text",
        ),
        d(
            "pkg/more.py",
            208,
            "bounds_out",
            "at_most_two->pathlib.Path.write_text",
        ),
        d("pkg/more.py", 217, "tags_either", "tags_either->json.dumps"),
        d("pkg/more.py", 222, "tags_kept", "tags_kept->json.dumps"),
        d(
            "pkg/narrowed.py",
            48,
            "show_all_counts",
            "counts->json.dumps",
        ),
        d(
            "pkg/narrowed.py",
            80,
            "show_gathered",
            "gather->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            100,
            "show_first",
            "first->builtins.print",
        ),
        d("pkg/narrowed.py", 111, "show_column", "column->json.dumps"),
        d(
            "pkg/narrowed.py",
            153,
            "show_into_listed",
            "into_listed->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            163,
            "show_into_typed",
            "into_typed->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            174,
            "show_into_mapping",
            "into_mapping->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            196,
            "show_stored_after_other_read",
            "stored_after_other_read->json.dumps",
        ),
        d(
            "pkg/narrowed.py",
            200,
            "read_on_one_side",
            "read_on_one_side->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            208,
            "show_read_on_one_side",
            "read_on_one_side->json.dumps",
        ),
        d(
            "pkg/narrowed.py",
            224,
            "show_joined_by_hand",
            "joined_by_hand->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            235,
            "show_formatted_by_hand",
            "formatted_by_hand->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            243,
            "show_each",
            "show_each->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            260,
            "show_added",
            "added->builtins.print",
        ),
        d(
            "pkg/narrowed.py",
            283,
            "show_single",
            "either_side->json.dumps",
        ),
        d("pkg/shapes.py", 47, "handed", "handed->json.dumps"),
        d(
            "pkg/shapes.py",
            63,
            "handed_yaml_unsorted",
            "handed_yaml_unsorted->yaml.safe_dump",
        ),
        d("pkg/shapes.py", 67, "printed", "listed->builtins.print"),
        d(
            "pkg/shapes.py",
            75,
            "pretty_unsorted",
            "pretty_unsorted->pprint.pp",
        ),
        d("pkg/shapes.py", 83, "raised", "listed->builtins.ValueError"),
        d("pkg/shapes.py", 87, "emitted", "emitted->sys.stdout.write"),
        d(
            "pkg/shapes.py",
            91,
            "picked",
            "first->pathlib.Path.write_text",
        ),
        d(
            "pkg/shapes.py",
            95,
            "joined",
            "generated->pathlib.Path.write_text",
        ),
        d(
            "pkg/shapes.py",
            99,
            "formatted",
            "listed->pathlib.Path.write_text",
        ),
        d("pkg/shapes.py", 103, "kinds", "kinds->json.dumps"),
        d(
            "pkg/shapes.py",
            127,
            "local_only",
            "local_only->pathlib.Path.write_text",
        ),
        d("pkg/shapes.py", 136, "per_line", "per_line->builtins.print"),
        d("pkg/shapes.py", 147, "streamed", "streamed->open().write"),
    ]
}

#[test]
fn set_orders_reaching_an_output_across_a_call_are_reported() {
    let p = project("eff112_reports");
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(found(&diags), expected(), "{version}");
    }
}

#[test]
fn a_template_carries_the_order_of_its_values() {
    let p = Project::new("eff112_templates");
    p.write("pkg/__init__.py", "")
        .write("pkg/templates.py", TEMPLATES);
    let diags = diagnostics(
        &p,
        &["--extend-select", "EFF112", "--target-version", "py314"],
    );
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/templates.py",
                9,
                "show_listed",
                "listed->builtins.print"
            ),
            d(
                "pkg/templates.py",
                17,
                "show_handed",
                "show_handed->builtins.print"
            ),
            d(
                "pkg/templates.py",
                25,
                "show_converted",
                "converted->builtins.print"
            ),
            d(
                "pkg/templates.py",
                33,
                "show_nested",
                "nested->builtins.print"
            ),
        ]
    );
}

/// Orders kept in an attribute of an object: stored by a function, a method, a constructor a
/// value is handed to, and a method filling the list the attribute holds, then written by another
/// method, a method of a derived class, or a function of another module given the object. An
/// attribute stored sorted, sorted where it is read, written with sorted keys, or measured, and
/// the attribute of the same name of another class, are not reported.
const KEPT: &str = r#"import json
from pathlib import Path


class Field:
    def __init__(self, extras: dict[str, object]) -> None:
        self.extras = extras
        self.extra_json: dict[str, object] = {}
        self.sorted_json: dict[str, object] = {}


class Other:
    def __init__(self) -> None:
        self.extra_json: dict[str, object] = {}


def collect(field: Field, names: list[str]) -> None:
    keys = {n for n in names if n in field.extras}
    field.extra_json = {k: field.extras[k] for k in keys}
    field.sorted_json = {k: field.extras[k] for k in sorted(keys)}


def render(field: Field) -> str:
    return ", ".join(f"{k}={v!r}" for k, v in field.extra_json.items())


class Registry:
    def __init__(self, names: list[str]) -> None:
        self.keys = {n: 1 for n in set(names)}

    def dump(self, out: Path) -> None:
        out.write_text(json.dumps(self.keys))

    def dump_sorted(self, out: Path) -> None:
        out.write_text(json.dumps(self.keys, sort_keys=True))


class Holder:
    def __init__(self, items: list[str]) -> None:
        self.items = items


def build(names: list[str]) -> Holder:
    return Holder(list({n for n in names}))


class Lines:
    def __init__(self) -> None:
        self.lines: list[str] = []

    def fill(self, names: set[str]) -> None:
        for n in names:
            self.lines.append(n)


class Base:
    def __init__(self, names: list[str]) -> None:
        self.tags = [n for n in set(names)]


class Derived(Base):
    def show(self) -> None:
        print(", ".join(self.tags))


def collect_again(field: Field, names: list[str]) -> None:
    field.extra_json = {k: 1 for k in set(names)}


class Index:
    def __init__(self) -> None:
        self.by_name: dict[str, int] = {}

    def fill(self, names: set[str]) -> None:
        for n in names:
            self.by_name[n] = 1

    def dump(self, out: Path) -> None:
        out.write_text(json.dumps(self.by_name))


def stash(obj, names: list[str]) -> None:
    obj.kept = list(set(names))
"#;

const KEPT_USE: &str = r#"import json
from pathlib import Path

from pkg.kept import Field, Holder, Lines, Other, render


def write(field: Field, out: Path) -> None:
    out.write_text(render(field))


def write_sorted(field: Field, out: Path) -> None:
    out.write_text(json.dumps(field.sorted_json))


def write_resorted(field: Field, out: Path) -> None:
    out.write_text(", ".join(sorted(field.extra_json)))


def write_other(other: Other, out: Path) -> None:
    out.write_text(json.dumps(other.extra_json))


def show(holder: Holder) -> None:
    print(", ".join(holder.items))


def emit(lines: Lines, out: Path) -> None:
    out.write_text("\n".join(lines.lines))


def count(lines: Lines) -> None:
    print(len(lines.lines))
"#;

/// Orders written in the function taking them, and the forms that do not write one: sorted keys,
/// a sorted value, and a list filtered by a set, which keeps the list's order.
const LOCAL: &str = r#"import json
from pathlib import Path


def same_function(names: list[str], out: Path) -> None:
    out.write_text(", ".join({n.upper() for n in names}))


def dict_dump(names: list[str], out: Path) -> None:
    keys = {n for n in names}
    out.write_text(json.dumps({k: 1 for k in keys}))


def dict_dump_sorted(names: list[str], out: Path) -> None:
    keys = {n for n in names}
    out.write_text(json.dumps({k: 1 for k in keys}, sort_keys=True))


def joined_sorted(names: list[str], out: Path) -> None:
    out.write_text(", ".join(sorted({n.upper() for n in names})))


def filtered(names: list[str], out: Path) -> None:
    wanted = set(names)
    out.write_text(", ".join(n for n in names if n in wanted))
"#;

#[test]
fn orders_kept_on_objects_and_written_where_taken_are_reported() {
    let p = Project::new("eff112_kept");
    p.write("pkg/__init__.py", "")
        .write("pkg/kept.py", KEPT)
        .write("pkg/kept_use.py", KEPT_USE)
        .write("pkg/local.py", LOCAL);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d(
                    "pkg/kept.py",
                    32,
                    "Registry.dump",
                    "Registry.__init__->json.dumps"
                ),
                d(
                    "pkg/kept.py",
                    63,
                    "Derived.show",
                    "Base.__init__->builtins.print"
                ),
                d("pkg/kept.py", 79, "Index.dump", "Index.fill->json.dumps"),
                d(
                    "pkg/kept_use.py",
                    8,
                    "write",
                    "collect->pathlib.Path.write_text"
                ),
                d("pkg/kept_use.py", 24, "show", "build->builtins.print"),
                d(
                    "pkg/kept_use.py",
                    28,
                    "emit",
                    "Lines.fill->pathlib.Path.write_text"
                ),
                d(
                    "pkg/local.py",
                    6,
                    "same_function",
                    "same_function->pathlib.Path.write_text"
                ),
                d("pkg/local.py", 11, "dict_dump", "dict_dump->json.dumps"),
            ],
            "{version}"
        );
    }
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let written = diags
        .iter()
        .find(|d| d["path"] == "pkg/kept_use.py" && d["line"] == 8)
        .expect("the write of the kept order is reported");
    assert!(written["message"].as_str().unwrap().contains(
        "taken by iterating a set at line 19 in `collect`, kept in `Field.extra_json`, reaches"
    ));
    assert!(
        written["related"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["message"] == "`collect` stores it in `Field.extra_json`")
    ); // A file the configuration leaves out of the rule keeps no report of its own.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint.per-file-ignores]\n\"pkg/local.py\" = [\"EFF112\"]\n",
    );
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert!(
        found(&diags)
            .iter()
            .all(|(path, ..)| path != "pkg/local.py")
    );
    assert_eq!(found(&diags).len(), 6);
}

/// Directory listings, whose entries come in the order the file system keeps them: every
/// catalog call listing a directory, reaching an output through a call or in the function
/// itself, and the uses that do not keep the order: sorted, only tested for membership, reduced
/// (`any`, `all`, `len`, `sum`), and one entry written per file. A listing of `/proc` is no
/// listing, also called as a function imported from `os`; a listing of a directory made by a call
/// without arguments is one. A loop printing a line made of the element (formatted, added,
/// through a method or a call) while it works on the element writes a progress line, also when
/// it returns or keeps what the work gave; a loop only filtering, also under `not`, lists. A test
/// nested more than three joins deep is not proven only a test: the loop counts as working. A
/// loop moving or copying each entry (`Path.replace`, `Path.copy`) works on it; one calling only
/// a text method of the same name (`str.replace`) lists.
const LISTING: &str = r#"import glob
import os
from pathlib import Path


def schema_files(directory: Path) -> list[Path]:
    return [p for p in directory.rglob("*.json") if p.is_file()]


def merge(directory: Path, out: Path) -> None:
    out.write_text("\n".join(p.read_text() for p in schema_files(directory)))


def fine_sorted(directory: Path, out: Path) -> None:
    out.write_text("\n".join(p.read_text() for p in sorted(directory.rglob("*.json"))))


def names(directory: str) -> list[str]:
    return os.listdir(directory)


def show_names(directory: str) -> None:
    print(", ".join(names(directory)))


def listed_here(directory: Path, out: Path) -> None:
    out.write_text("\n".join(str(p) for p in directory.iterdir()))


def globbed(pattern: str) -> None:
    for name in glob.glob(pattern):
        print(name)


def lazily(pattern: str) -> list[str]:
    return list(glob.iglob(pattern))


def show_lazily(pattern: str) -> None:
    print(lazily(pattern))


def scanned(directory: str) -> list[str]:
    return [e.name for e in os.scandir(directory)]


def show_scanned(directory: str) -> None:
    print(scanned(directory))


def walked(directory: str) -> list[str]:
    found = []
    for root, _dirs, files in os.walk(directory):
        for f in files:
            found.append(os.path.join(root, f))
    return found


def show_walked(directory: str) -> None:
    print(walked(directory))


def path_walked(directory: Path, out: Path) -> None:
    out.write_text(str([str(root) for root, _dirs, _files in directory.walk()]))


def globbed_path(directory: Path, out: Path) -> None:
    out.write_text(",".join(p.name for p in directory.glob("*.py")))


def has_json(directory: Path) -> bool:
    return any(p.suffix == ".json" for p in directory.iterdir())


def count(directory: str) -> None:
    print(len(os.listdir(directory)))


def total(directory: Path) -> None:
    print(sum(p.stat().st_size for p in directory.iterdir()))


def contains(directory: str, name: str) -> None:
    print(name in set(os.listdir(directory)))


def member(directory: str, name: str) -> None:
    print(name in os.listdir(directory))


def every(directory: Path) -> None:
    print(all(p.is_file() for p in directory.iterdir()))


def per_file(directory: Path, root: Path) -> None:
    for p in directory.iterdir():
        (root / p.name).write_text(p.read_text())


def filtered_listing(directory: Path) -> None:
    for p in directory.iterdir():
        if p.is_file() and p.name.startswith("profile_"):
            print(p.name)


def removing(pattern: str) -> None:
    for name in glob.glob(pattern):
        print(f"removing {name}")
        os.remove(name)


def convert(path: Path) -> None:
    path.with_suffix(".bak").write_bytes(path.read_bytes())


def converting(directory: Path) -> None:
    for p in directory.iterdir():
        print("converting", p.name)
        convert(p)


def creating(names: list[str]) -> None:
    for name in {n.upper() for n in names}:
        print("creating", name)
        os.makedirs(name)


def sorted_in_place(directory: Path) -> None:
    files = list(directory.glob("*.txt"))
    files.sort(key=lambda p: p.name)
    print(files)


def pids() -> list[str]:
    return os.listdir("/proc")


def show_pids() -> None:
    print(", ".join(pids()))


def show_tasks(pid: str) -> None:
    print([p.name for p in (Path("/proc") / pid / "task").iterdir()])


def imported_names(directory: str) -> None:
    from os import listdir

    print(listdir(directory))


def imported_pids() -> None:
    from os import listdir

    print(listdir("/proc"))


def here() -> None:
    print([p.name for p in Path.cwd().iterdir()])


def deleting(pattern: str) -> None:
    for name in glob.glob(pattern):
        print("deleting " + name)
        os.remove(name)


def unlinking(directory: Path) -> None:
    for p in directory.iterdir():
        print("unlinking", p.name.lower())
        p.unlink()


def removing_named(pattern: str) -> None:
    for name in glob.glob(pattern):
        print("removing", str(name))
        os.remove(name)


def load_first(directory: Path) -> str:
    for p in directory.iterdir():
        print("loading", p.name)
        return p.read_text()
    return ""


def backing_up(directory: Path, root: Path) -> None:
    for p in directory.iterdir():
        print("backing up", p.name)
        data = p.read_bytes()
        (root / p.name).write_bytes(data)


def files_only(directory: Path) -> None:
    for p in directory.iterdir():
        if not p.is_file():
            continue
        print(p.name)


def deeply_filtered(directory: Path) -> None:
    for p in directory.iterdir():
        if (not (p.is_file() and p.suffix == ".py") or p.is_dir()) and p.name != "x":
            print(p.name)


def moving(directory: Path, target: Path) -> None:
    for p in directory.iterdir():
        print("moving", p.name)
        p.replace(target / p.name)


def copying(directory: Path, target: Path) -> None:
    for p in directory.glob("*.json"):
        print("copying", p.name)
        p.copy(target / p.name)


def renaming_text(pattern: str) -> None:
    for name in glob.glob(pattern):
        print("renaming", name)
        name.replace("-", "_")
"#;

#[test]
fn directory_listings_reaching_an_output_are_reported() {
    let p = Project::new("eff112_listing");
    p.write("pkg/__init__.py", "")
        .write("pkg/listing.py", LISTING);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d(
                    "pkg/listing.py",
                    11,
                    "merge",
                    "schema_files->pathlib.Path.write_text"
                ),
                d("pkg/listing.py", 23, "show_names", "names->builtins.print"),
                d(
                    "pkg/listing.py",
                    27,
                    "listed_here",
                    "listed_here->pathlib.Path.write_text"
                ),
                d("pkg/listing.py", 31, "globbed", "globbed->builtins.print"),
                d(
                    "pkg/listing.py",
                    40,
                    "show_lazily",
                    "lazily->builtins.print"
                ),
                d(
                    "pkg/listing.py",
                    48,
                    "show_scanned",
                    "scanned->builtins.print"
                ),
                d(
                    "pkg/listing.py",
                    60,
                    "show_walked",
                    "walked->builtins.print"
                ),
                d(
                    "pkg/listing.py",
                    64,
                    "path_walked",
                    "path_walked->pathlib.Path.write_text"
                ),
                d(
                    "pkg/listing.py",
                    68,
                    "globbed_path",
                    "globbed_path->pathlib.Path.write_text"
                ),
                d(
                    "pkg/listing.py",
                    101,
                    "filtered_listing",
                    "filtered_listing->builtins.print"
                ),
                d(
                    "pkg/listing.py",
                    149,
                    "imported_names",
                    "imported_names->builtins.print"
                ),
                d("pkg/listing.py", 159, "here", "here->builtins.print"),
                d(
                    "pkg/listing.py",
                    195,
                    "files_only",
                    "files_only->builtins.print"
                ),
                d(
                    "pkg/listing.py",
                    220,
                    "renaming_text",
                    "renaming_text->builtins.print"
                ),
            ],
            "{version}"
        );
    }
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let merged = diags
        .iter()
        .find(|d| d["path"] == "pkg/listing.py" && d["line"] == 11)
        .expect("the merge of a listing is reported");
    assert_eq!(
        merged["message"],
        "the order of a directory listing, taken by listing a directory at line 7 in `schema_files`, reaches `pathlib.Path.write_text` (line 11): it differs between file systems and machines, as a directory lists its entries in the order the file system keeps them"
    );
    assert!(
        merged["related"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["message"] == "`schema_files` takes the order of a directory listing here")
    );
}

const NARROW: &str = r#"import json


def sorted_copy(names: list[str]) -> None:
    items = list({n.upper() for n in names})
    items.sort()
    print(", ".join(items))


def filled_then_sorted(names: list[str]) -> list[str]:
    out = []
    for k in {n.upper() for n in names}:
        out.append(k)
    out.sort(key=lambda k: (len(k), k))
    return out


def show_filled(names: list[str]) -> None:
    print(", ".join(filled_then_sorted(names)))


class Sorted:
    def __init__(self, names: list[str]) -> None:
        self.names = []
        for k in {n.upper() for n in names}:
            self.names.append(k)
        self.names.sort()

    def show(self) -> None:
        print(", ".join(self.names))


def upper_names(names: list[str]) -> list[str]:
    return list({n.upper() for n in names})


def picked_message(names: list[str]) -> None:
    raise ValueError(f"unknown {upper_names(names)[0]}")


def next_message(names: list[str]) -> None:
    raise ValueError("unknown " + next(iter(upper_names(names))))


def picked_printed(names: list[str]) -> None:
    print(list({n.upper() for n in names})[0])


def sliced_printed(names: list[str]) -> None:
    print(list({n.upper() for n in names})[:2])


def first_failing(names: list[str]) -> None:
    for k in upper_names(names):
        if k.startswith("_"):
            raise ValueError("bad name {}".format(k.lower()))


def first_parts(names: list[str]) -> None:
    for k in upper_names(names):
        raise ValueError(f"bad {k.split('.')}")


class Table:
    def __init__(self, names: list[str]) -> None:
        self.table = {k: 1 for k in {n.upper() for n in names}}
        self.db = {}
        self.db["names"] = list({n.lower() for n in names})

    def listed(self) -> None:
        print(list(self.table))

    def dump(self) -> None:
        print(json.dumps(self.db))


class Lookup:
    def __init__(self, table) -> None:
        self.table = table

    def show(self, name) -> None:
        print(self.table[name])

    def show_all(self) -> None:
        print(list(self.table))


def make_lookup(names: list[str]) -> Lookup:
    return Lookup({k: 1 for k in {n.upper() for n in names}})


class Base:
    def __init__(self) -> None:
        self._kinds: list[str] = []

    @property
    def kinds(self) -> list[str]:
        return self._kinds

    def get_kinds(self) -> list[str]:
        return self._kinds


class Stores(Base):
    def __init__(self, names: list[str]) -> None:
        super().__init__()
        self._kinds = list({n.upper() for n in names})

    def show(self) -> None:
        print(", ".join(self.get_kinds()))


class Sibling(Base):
    def show(self) -> None:
        print(", ".join(self.get_kinds()))
"#;

/// The shapes the judged corpus sample showed false or one element only: a list sorted in
/// place, one element reaching a raised message (a pick, `next()`, a loop raising for the
/// first element it finds), a read by key of an attribute's mapping, a store at a constant key,
/// and a store in a sibling class read through the common base's method. A pick printed and a
/// slice stay reported, and so do a mapping's keys listed and the storing class's own read.
#[test]
fn sorted_in_place_single_elements_and_keyed_reads_are_not_reported() {
    let p = Project::new("eff112_narrow");
    p.write("pkg/__init__.py", "")
        .write("pkg/narrow.py", NARROW);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d(
                    "pkg/narrow.py",
                    46,
                    "picked_printed",
                    "picked_printed->builtins.print"
                ),
                d(
                    "pkg/narrow.py",
                    50,
                    "sliced_printed",
                    "sliced_printed->builtins.print"
                ),
                d(
                    "pkg/narrow.py",
                    71,
                    "Table.listed",
                    "Table.__init__->builtins.print"
                ),
                d(
                    "pkg/narrow.py",
                    85,
                    "Lookup.show_all",
                    "make_lookup->builtins.print"
                ),
                d(
                    "pkg/narrow.py",
                    110,
                    "Stores.show",
                    "Stores.__init__->builtins.print"
                ),
            ],
            "{version}"
        );
    }
}

/// Sorts and picks by a key that may give two elements the same key: a stable sort keeps the
/// ties in the order taken, so the order flows on, for a set and for a directory listing. A key
/// that tells every pair apart ends it: no key, `key=None`, a tuple ending with the element, the
/// key of a mapping's items, and the name of an entry of one directory.
const KEY_TIES: &str = r#"import sys
from operator import attrgetter, itemgetter
from pathlib import Path


def import_line(module: str, names: set[str]) -> str:
    return f"from {module} import {', '.join(sorted(names, key=str.lower))}"


def import_line_total(module: str, names: set[str]) -> str:
    return f"from {module} import {', '.join(sorted(names, key=lambda n: (n.lower(), n)))}"


def import_line_plain(module: str, names: set[str]) -> str:
    return f"from {module} import {', '.join(sorted(names, key=None))}"


def inputs(directory: Path) -> list[Path]:
    files = [path for path in directory.rglob("*.json") if path.is_file()]
    return sorted(files, key=attrgetter("name"))


def inputs_total(directory: Path) -> list[Path]:
    files = [path for path in directory.rglob("*.json") if path.is_file()]
    return sorted(files, key=lambda path: (path.name, path))


def first_name(names: set[str]) -> str:
    return min(names, key=str.lower)


def first_name_total(names: set[str]) -> str:
    return max(names, key=lambda n: (len(n), n))


def last_input(directory: Path) -> Path:
    return max(directory.glob("*.json"), key=len_of_name)


def len_of_name(path: Path) -> int:
    return len(path.name)


def listed_in_place(directory: Path) -> str:
    files = list(directory.iterdir())
    files.sort(key=attrgetter("suffix"))
    return ", ".join(str(f) for f in files)


def one_directory(directory: Path) -> str:
    files = list(directory.glob("*.json"))
    files.sort(key=lambda p: p.name)
    return ", ".join(str(f) for f in files)


def nested_directories(directory: Path) -> str:
    files = list(directory.glob("*/x.json"))
    files.sort(key=lambda p: p.name)
    return ", ".join(str(f) for f in files)


def items_by_key(names: set[str]) -> str:
    counts = {n: len(n) for n in names}
    first = sorted(counts.items(), key=lambda kv: kv[0])
    second = sorted(counts.items(), key=itemgetter(0))
    return f"{first} {second}"


def items_by_value(names: set[str]) -> str:
    counts = {n: len(n) for n in names}
    return f"{sorted(counts.items(), key=itemgetter(1))}"


def main() -> None:
    sys.stdout.write(import_line("pkg", {"Foo", "foo"}) + import_line_total("pkg", {"a"}))
    sys.stdout.write(import_line_plain("pkg", {"a"}))
    for path in inputs(Path()):
        sys.stdout.write(f"{path}\n")
    for path in inputs_total(Path()):
        sys.stdout.write(f"{path}\n")
    sys.stdout.write(first_name({"a", "A"}) + first_name_total({"a", "A"}))
    sys.stdout.write(f"{last_input(Path())}")
    sys.stdout.write(listed_in_place(Path()) + one_directory(Path()))
    sys.stdout.write(nested_directories(Path()))
    sys.stdout.write(items_by_key({"a"}) + items_by_value({"a"}))
"#;

#[test]
fn a_sort_key_that_ties_two_elements_keeps_the_order() {
    let p = Project::new("eff112_key_ties");
    p.write("pkg/__init__.py", "")
        .write("pkg/ties.py", KEY_TIES);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d("pkg/ties.py", 75, "main", "import_line->sys.stdout.write"),
                d("pkg/ties.py", 77, "main", "inputs->sys.stdout.write"),
                d("pkg/ties.py", 81, "main", "first_name->sys.stdout.write"),
                d("pkg/ties.py", 82, "main", "last_input->sys.stdout.write"),
                d(
                    "pkg/ties.py",
                    83,
                    "main",
                    "listed_in_place->sys.stdout.write"
                ),
                d(
                    "pkg/ties.py",
                    84,
                    "main",
                    "nested_directories->sys.stdout.write"
                ),
                d(
                    "pkg/ties.py",
                    85,
                    "main",
                    "items_by_value->sys.stdout.write"
                ),
            ],
            "{version}"
        );
    }
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let message = |line: u64| {
        let d = (diags.iter())
            .find(|d| d["rule_code"] == "EFF112" && d["line"] == line)
            .expect("reported");
        (d["message"].as_str().unwrap().to_owned(), d["help"].clone())
    };
    let (sorted_set, help) = message(75);
    assert_eq!(
        sorted_set,
        "the order of a set of strings, taken by sorting a set at line 7 in `import_line`, reaches `sys.stdout.write` (line 75): ties of `str.lower` keep the set's order, and it changes between runs, as string hashes are randomized per process"
    );
    assert!(
        help.as_str()
            .unwrap()
            .contains("`sorted(names, key=lambda n: (n.lower(), n))`"),
        "{help}"
    );
    assert_eq!(
        message(77).0,
        "the order of a directory listing, taken by listing a directory at line 19 in `inputs`, reaches `sys.stdout.write` (line 78): ties of `attrgetter(\"name\")` keep the listing's order, and it differs between file systems and machines, as a directory lists its entries in the order the file system keeps them"
    );
    assert!(
        message(85)
            .0
            .contains("ties of `itemgetter(1)` keep the set's order")
    );
}

/// A key each of whose values holds the element, as the value or as an item of a tuple at any
/// place, tells every pair apart: the values of a conditional expression, nested ones,
/// and the element before the other items. A value without the element (an item that may tie, a
/// call), the element unpacked with `*`, and a key that may return `None` may tie.
const KEY_VALUES: &str = r#"import json
from operator import itemgetter


def issue(names: set[str], alias: dict[str, str]) -> str:
    return json.dumps(sorted(names, key=lambda n: (alias[n], n) if n in alias else (n, "")))


def both_last(names: set[str], alias: dict[str, str]) -> str:
    return json.dumps(sorted(names, key=lambda n: (alias[n], n) if n in alias else (len(n), n)))


def element_first(names: set[str]) -> str:
    return json.dumps(sorted(names, key=lambda n: (n, len(n))))


def nested(names: set[str], a: bool, b: bool) -> str:
    return json.dumps(sorted(names, key=lambda n: n if a else ((n.lower(), n) if b else (n,))))


def items_swapped(names: set[str]) -> str:
    counts = {n: len(n) for n in names}
    return json.dumps(sorted(counts.items(), key=lambda kv: (kv[1], kv[0])))


def one_branch_without(names: set[str], alias: dict[str, str]) -> str:
    return json.dumps(sorted(names, key=lambda n: (alias[n], n) if n in alias else (len(n),)))


def one_branch_call(names: set[str], fold: bool) -> str:
    return json.dumps(sorted(names, key=lambda n: (n.lower(), n) if fold else n.upper()))


def unpacked(names: set[str]) -> str:
    return json.dumps(sorted(names, key=lambda n: (*n.lower(), *n)))


def no_value(names: set[str]) -> str:
    def key(n):
        if n:
            return (n.lower(), n)

    return json.dumps(sorted(names, key=key))
"#;

#[test]
fn a_key_whose_every_value_holds_the_element_ends_the_order() {
    let p = Project::new("eff112_key_values");
    p.write("pkg/__init__.py", "")
        .write("pkg/keys.py", KEY_VALUES);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d(
                    "pkg/keys.py",
                    27,
                    "one_branch_without",
                    "one_branch_without->json.dumps"
                ),
                d(
                    "pkg/keys.py",
                    31,
                    "one_branch_call",
                    "one_branch_call->json.dumps"
                ),
                d("pkg/keys.py", 35, "unpacked", "unpacked->json.dumps"),
                d("pkg/keys.py", 43, "no_value", "no_value->json.dumps"),
            ],
            "{version}"
        );
    }
}

/// Sort keys named by a function of the module: heki reads the function's body as a lambda's.
/// One whose every value holds the element tells every pair apart, as does one returning the
/// name of an entry of one directory. A key that may tie stays: a value without the element, a
/// path returning `None`, a name another module binds to another object or the module binds on
/// two paths, a function a decorator replaces, a function or class of another module, a class,
/// and a parameter or local of the key's name.
const NAMED_KEYS: &str = r#"import json
import sys
from pathlib import Path

from pkg.other import Version as OtherVersion
from pkg.other import depth_key as imported_key


def depth_key(name):
    return (name.count("/"), name)


def same(name):
    return name


def folded(name):
    return name.lower()


def maybe(name):
    if name:
        return (name.lower(), name)


def patched(name):
    return (len(name), name)


def entry_name(p):
    return p.name


def dir_name(p):
    if p.is_dir():
        return p.name


def by_item_key(kv):
    return kv[0]


def lowered(f):
    def wrapper(name):
        return f(name)[1].lower()

    return wrapper


@lowered
def replaced(name):
    return (len(name), name)


if sys.platform == "win32":

    def twice(name):
        return name.lower()

else:

    def twice(name):
        return (len(name), name)


class Version:
    def __init__(self, text):
        self.parts = text.split(".")


def by_depth(names: set[str]) -> str:
    return json.dumps(sorted(names, key=depth_key))


def by_same(names: set[str]) -> str:
    return json.dumps(sorted(names, key=same))


def deepest(names: set[str]) -> str:
    return json.dumps(max(names, key=depth_key))


def counts(names: set[str]) -> str:
    sizes = {n: len(n) for n in names}
    return json.dumps(sorted(sizes.items(), key=by_item_key))


def entries(root: Path) -> str:
    return json.dumps([str(p) for p in sorted(root.iterdir(), key=entry_name)])


def by_folded(names: set[str]) -> str:
    return json.dumps(sorted(names, key=folded))


def by_maybe(names: set[str]) -> str:
    return json.dumps(sorted(names, key=maybe))


def by_patched(names: set[str]) -> str:
    return json.dumps(sorted(names, key=patched))


def dirs(root: Path) -> str:
    return json.dumps([str(p) for p in sorted(root.iterdir(), key=dir_name)])


def by_imported(names: set[str]) -> str:
    return json.dumps(sorted(names, key=imported_key))


def by_class(names: set[str]) -> str:
    return json.dumps(sorted(names, key=Version))


def by_other_class(names: set[str]) -> str:
    return json.dumps(sorted(names, key=OtherVersion))


def by_parameter(names: set[str], depth_key) -> str:
    return json.dumps(sorted(names, key=depth_key))


def by_local(names: set[str]) -> str:
    depth_key = str.lower
    return json.dumps(sorted(names, key=depth_key))


def by_replaced(names: set[str]) -> str:
    return json.dumps(sorted(names, key=replaced))


def by_twice(names: set[str]) -> str:
    return json.dumps(sorted(names, key=twice))
"#;

const NAMED_KEYS_OTHER: &str = r#"def depth_key(name):
    return (name.count("/"), name)


class Version:
    def __init__(self, text):
        self.parts = text.split(".")
"#;

const NAMED_KEYS_PATCH: &str = r#"from pkg import named

named.patched = str.lower
"#;

#[test]
fn a_key_named_by_a_function_of_the_module_is_read_like_a_lambda() {
    let p = Project::new("eff112_named_keys");
    p.write("pkg/__init__.py", "")
        .write("pkg/named.py", NAMED_KEYS)
        .write("pkg/other.py", NAMED_KEYS_OTHER)
        .write("pkg/patch.py", NAMED_KEYS_PATCH);
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&diags),
        vec![
            d("pkg/named.py", 93, "by_folded", "by_folded->json.dumps"),
            d("pkg/named.py", 97, "by_maybe", "by_maybe->json.dumps"),
            d("pkg/named.py", 101, "by_patched", "by_patched->json.dumps"),
            d("pkg/named.py", 105, "dirs", "dirs->json.dumps"),
            d(
                "pkg/named.py",
                109,
                "by_imported",
                "by_imported->json.dumps"
            ),
            d("pkg/named.py", 113, "by_class", "by_class->json.dumps"),
            d(
                "pkg/named.py",
                117,
                "by_other_class",
                "by_other_class->json.dumps"
            ),
            d(
                "pkg/named.py",
                121,
                "by_parameter",
                "by_parameter->json.dumps"
            ),
            d("pkg/named.py", 126, "by_local", "by_local->json.dumps"),
            d(
                "pkg/named.py",
                130,
                "by_replaced",
                "by_replaced->json.dumps"
            ),
            d("pkg/named.py", 134, "by_twice", "by_twice->json.dumps"),
        ]
    );
    let messages: Vec<&str> = (diags.iter())
        .filter(|d| d["rule_code"] == "EFF112")
        .filter_map(|d| d["message"].as_str())
        .collect();
    assert!(
        messages[0].contains("ties of `folded` keep the set's order"),
        "{messages:?}"
    );
    assert!(
        messages[3].contains("ties of `dir_name` keep the listing's order"),
        "{messages:?}"
    );
}

/// A key function the module defines twice (the branches of a platform test) is read only when
/// every definition tells every pair apart, whichever order the definitions come in.
const TWICE_KEYS: &str = r#"import json
import sys

if sys.platform == "win32":

    def total_first(name):
        return (len(name), name)

else:

    def total_first(name):
        return name.lower()


if sys.platform == "win32":

    def total_last(name):
        return name.lower()

else:

    def total_last(name):
        return (len(name), name)


if sys.platform == "win32":

    def both_total(name):
        return (len(name), name)

else:

    def both_total(name):
        return (name.lower(), name)


def by_total_first(names: set[str]) -> str:
    return json.dumps(sorted(names, key=total_first))


def by_total_last(names: set[str]) -> str:
    return json.dumps(sorted(names, key=total_last))


def by_both_total(names: set[str]) -> str:
    return json.dumps(sorted(names, key=both_total))
"#;

#[test]
fn a_key_defined_twice_is_read_only_when_every_definition_tells_every_pair_apart() {
    let p = Project::new("eff112_twice_keys");
    p.write("pkg/__init__.py", "")
        .write("pkg/twice.py", TWICE_KEYS);
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/twice.py",
                38,
                "by_total_first",
                "by_total_first->json.dumps"
            ),
            d(
                "pkg/twice.py",
                42,
                "by_total_last",
                "by_total_last->json.dumps"
            ),
        ]
    );
}

/// A decorator can replace one definition with a key that ties, even when both
/// undecorated bodies include the whole name.
#[test]
fn a_replacement_on_either_definition_can_leave_ties() {
    let p = Project::new("eff112_replaced_key");
    let source = r#"import json
import sys

def replace(fn):
    return lambda name: name.lower()

if sys.platform == "win32":
    @replace
    def first(name):
        return len(name), name

    def last(name):
        return len(name), name
else:
    def first(name):
        return len(name), name

    @replace
    def last(name):
        return len(name), name

def by_first(names: set[str]) -> str:
    return json.dumps(sorted(names, key=first))

def by_last(names: set[str]) -> str:
    return json.dumps(sorted(names, key=last))
"#;
    p.write("pkg/__init__.py", "")
        .write("pkg/replaced.py", source);
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![
            d("pkg/replaced.py", 23, "by_first", "by_first->json.dumps"),
            d("pkg/replaced.py", 26, "by_last", "by_last->json.dumps"),
        ]
    );
}

/// Either key distinguishes the entries of one directory. Two subdirectories may
/// contain files of the same name, which the second key cannot tell apart.
#[test]
fn each_definition_can_distinguish_entries_in_its_own_way() {
    let p = Project::new("eff112_entry_keys");
    let source = r#"import json
from pathlib import Path
import sys

if sys.platform == "win32":
    def rank(path):
        return path.name, path
else:
    def rank(path):
        return path.name

def one(root: Path) -> str:
    return json.dumps([str(p) for p in sorted(root.iterdir(), key=rank)])

def several(root: Path) -> str:
    return json.dumps([str(p) for p in sorted(root.rglob("*.json"), key=rank)])
"#;
    p.write("pkg/__init__.py", "")
        .write("pkg/listing.py", source);
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![d("pkg/listing.py", 16, "several", "several->json.dumps")]
    );
}

/// A local import can keep the call, while a parameter can shadow the same module import.
#[test]
fn a_local_sort_key_uses_the_decorator_in_its_enclosing_scope() {
    let p = Project::new("eff112_local_key_decorator");
    let source = r#"import json
from functools import wraps

def local(names: set[str]) -> str:
    from functools import wraps as keep
    @keep(str.lower)
    def rank(name):
        return name.lower(), name
    return json.dumps(sorted(names, key=rank))

def inherited(names: set[str]) -> str:
    @wraps(str.lower)
    def rank(name):
        return name.lower(), name
    return json.dumps(sorted(names, key=rank))

def shadowed(names: set[str], wraps) -> str:
    @wraps(str.lower)
    def rank(name):
        return name.lower(), name
    return json.dumps(sorted(names, key=rank))
"#;
    p.write("pkg/__init__.py", "")
        .write("pkg/nested.py", source);
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![d("pkg/nested.py", 21, "shadowed", "shadowed->json.dumps")]
    );
}

/// A decorator can be imported or shadowed outside the function that sorts the names.
#[test]
fn a_sort_key_decorator_can_come_from_a_factory() {
    let p = Project::new("eff112_factory_decorator");
    let source = r#"import json
from functools import wraps

def shadow_in_factory(wraps):
    def emit(names: set[str]) -> str:
        @wraps(str.lower)
        def rank(name):
            return name.lower(), name
        return json.dumps(sorted(names, key=rank))
    return emit

def import_in_factory():
    from functools import wraps as keep
    def emit(names: set[str]) -> str:
        @keep(str.lower)
        def rank(name):
            return name.lower(), name
        return json.dumps(sorted(names, key=rank))
    return emit

def local_import(names: set[str]) -> str:
    import functools as ft
    @ft.wraps(str.lower)
    def rank(name):
        return name.lower(), name
    return json.dumps(sorted(names, key=rank))

def local_parameter(names: set[str], wraps) -> str:
    @wraps(str.lower)
    def rank(name):
        return name.lower(), name
    return json.dumps(sorted(names, key=rank))
"#;
    p.write("pkg/__init__.py", "")
        .write("pkg/nested.py", source);
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![
            d(
                "pkg/nested.py",
                9,
                "shadow_in_factory.<locals>.emit",
                "shadow_in_factory.<locals>.emit->json.dumps"
            ),
            d(
                "pkg/nested.py",
                32,
                "local_parameter",
                "local_parameter->json.dumps"
            ),
        ]
    );
}

/// A method closes over its factory. The intervening class binds both names
/// differently, but neither binding is visible inside the method.
#[test]
fn a_sort_key_decorator_skips_the_enclosing_class_namespace() {
    let p = Project::new("eff112_key_factory_class");
    p.write(
        "keys.py",
        r#"import json

def factory(replace):
    from functools import wraps as keep
    class Printer:
        keep = replace
        from functools import wraps as replace

        def render(self, names: set[str]):
            @keep(str.lower)
            def rank(name):
                return name.lower(), name
            return json.dumps(sorted(names, key=rank))

        def render_replaced(self, names: set[str]):
            @replace(str.lower)
            def rank(name):
                return name.lower(), name
            return json.dumps(sorted(names, key=rank))
    return Printer
"#,
    );
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![d(
            "keys.py",
            19,
            "factory.<locals>.Printer.render_replaced",
            "factory.<locals>.Printer.render_replaced->json.dumps"
        )]
    );
}

/// The module reads its own import directly. The decorator preserves both keys,
/// so only the second sort can tie distinct elements.
#[test]
fn a_module_sort_key_uses_the_decorator_imported_in_that_module() {
    let p = Project::new("eff112_module_key_decorator");
    let source = r#"from functools import wraps
import json

@wraps(str)
def rank(name):
    return name

@wraps(str)
def folded(name):
    return name.lower()

print(json.dumps(sorted({"A", "a"}, key=rank)))
print(json.dumps(sorted({"A", "a"}, key=folded)))
"#;
    p.write("keys.py", source);
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![d("keys.py", 13, "<module>", "<module>->json.dumps")]
    );
}

/// A global decorator can keep the original function when the factory's parameter might
/// replace it, or replace the function when the factory's import would keep it.
#[test]
fn a_global_sort_key_decorator_bypasses_factory_bindings() {
    let p = Project::new("eff112_global_key_decorator");
    let source = r#"import json
from functools import wraps
import functools as ft

def factory(wraps, ft):
    def emit(names: set[str]) -> str:
        global wraps
        @wraps(str.lower)
        def rank(name):
            return name.lower(), name
        return json.dumps(sorted(names, key=rank))
    def middle():
        global ft
        def encode(names: set[str]) -> str:
            @ft.wraps(str.lower)
            def rank(name):
                return name.lower(), name
            return json.dumps(sorted(names, key=rank))
        return encode
    return emit, middle

def replace(f):
    return lambda key: str.lower

def other():
    from functools import wraps as replace
    def emit(names: set[str]) -> str:
        global replace
        @replace(str.lower)
        def rank(name):
            return name.lower(), name
        return json.dumps(sorted(names, key=rank))
    return emit
"#;
    p.write("pkg/__init__.py", "")
        .write("pkg/nested.py", source);
    let ds = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&ds),
        vec![d(
            "pkg/nested.py",
            32,
            "other.<locals>.emit",
            "other.<locals>.emit->json.dumps"
        )]
    );
}

/// A container the function stores items into at keys that are no position (an entry listed
/// or a set's element, text, a text constant) is a mapping, even when it comes in as a parameter
/// or by a choice: an item read from it at another key is looked up by key, whatever order the
/// keys went in. Its order still reaches an output written whole, listed, iterated or through
/// `keys()`, and a list filled in order and read by position is a pick.
const KEYED_STORES: &str = r#"import glob
import os
from pathlib import Path


def by_key(pre, name):
    for gl in glob.iglob("*.txt"):
        pre[gl] = 1
    print(pre[name])


def by_key_chosen(data, name, fresh: bool):
    table = {} if fresh else data.table
    for gl in glob.iglob("*.txt"):
        table[gl] = gl.upper()
    print(table[name] if name in table else "")


def by_text_constant(sizes, name):
    sizes["total"] = 0
    for entry in os.scandir("."):
        sizes[entry.name] = entry.stat().st_size
    print(sizes[name])


def by_set_element(pre, names: set[str], name):
    for n in names:
        pre[n] = len(n)
    print(pre[name])


def by_text(sizes, label: str, name):
    sizes[label] = 0
    for entry in os.scandir("."):
        sizes[entry.name] = entry.stat().st_size
    print(sizes[name])


def by_path(pre, root: Path, name):
    for p in root.iterdir():
        pre[p] = p.stat().st_size
    print(pre[name])


def whole(pre):
    for gl in glob.iglob("*.txt"):
        pre[gl] = 1
    print(pre)


def keys_listed(pre):
    for gl in glob.iglob("*.txt"):
        pre[gl] = 1
    print(list(pre))


def keys_iterated(pre):
    for gl in os.listdir("."):
        pre[gl] = 1
    for k in pre:
        print(k)


def keys_method(pre):
    for gl in glob.iglob("*.txt"):
        pre[gl] = 1
    print(", ".join(pre.keys()))


def by_position(out, i):
    for gl in glob.iglob("*.txt"):
        out.append(gl)
    print(out[i])
"#;

#[test]
fn a_container_filled_at_keys_and_read_by_key_is_not_reported() {
    let p = Project::new("eff112_keyed_stores");
    p.write("pkg/__init__.py", "")
        .write("pkg/keyed.py", KEYED_STORES);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d("pkg/keyed.py", 46, "whole", "whole->builtins.print"),
                d(
                    "pkg/keyed.py",
                    52,
                    "keys_listed",
                    "keys_listed->builtins.print"
                ),
                d(
                    "pkg/keyed.py",
                    58,
                    "keys_iterated",
                    "keys_iterated->builtins.print"
                ),
                d(
                    "pkg/keyed.py",
                    65,
                    "keys_method",
                    "keys_method->builtins.print"
                ),
                d(
                    "pkg/keyed.py",
                    71,
                    "by_position",
                    "by_position->builtins.print"
                ),
            ],
            "{version}"
        );
    }
}

/// A value stored under a constant key of a dict or a list keeps its order when the item is read
/// back under that key on a path from the store: a store, a display, `dict()` with a call between,
/// `get`, a position, one branch, a tying sort in place, a return, a loop element. Silent: another
/// key, a store at an unknown key before the read, a read at an unknown key, the item replaced by a
/// sorted copy or sorted in place, a container handed in with a call between, a deleted item.
const ITEMS: &str = r#"import json
import os


def log(msg):
    pass


def stored(path):
    table = {}
    table["items"] = os.listdir(path)
    print(table["items"])


def displayed(path):
    table = {"items": os.listdir(path), "count": 0}
    print(table["items"])


def made_by_dict(path):
    table = dict()
    table["items"] = os.listdir(path)
    log("stored")
    print(table.get("items", []))


def at_a_position(path):
    slots = [None, None]
    slots[1] = os.listdir(path)
    print(slots[1])


def on_one_branch(path, fresh: bool):
    table = {"items": []}
    if fresh:
        table["items"] = os.listdir(path)
    json.dump(table["items"], open("out.json", "w"))


def tied(path):
    table = {}
    table["items"] = os.listdir(path)
    table["items"].sort(key=len)
    print(table["items"])


def returned(path):
    table = {"items": os.listdir(path)}
    return table["items"]


def shows_returned(path):
    print(returned(path))


def element(names: list[str]):
    last = {}
    for name in {n.lower() for n in names}:
        last["name"] = name
        print(last["name"])


def another_key(path):
    table = {}
    table["items"] = os.listdir(path)
    print(table["count"])


def unknown_key_stored(path, key):
    table = {}
    table["items"] = os.listdir(path)
    table[key] = []
    print(table["items"])


def unknown_key_read(path, key):
    table = {}
    table["items"] = os.listdir(path)
    print(table[key])


def replaced(path):
    table = {}
    table["items"] = os.listdir(path)
    table["items"] = sorted(table["items"])
    print(table["items"])


def sorted_in_place(path):
    table = {}
    table["items"] = os.listdir(path)
    table["items"].sort()
    print(table["items"])


def handed_in(table, path):
    table["items"] = os.listdir(path)
    log("stored")
    print(table["items"])


def deleted(path):
    table = {}
    table["items"] = os.listdir(path)
    del table["items"]
    table["items"] = []
    print(table["items"])
"#;

#[test]
fn an_order_stored_under_a_key_is_read_back_under_it() {
    let p = Project::new("eff112_items");
    p.write("pkg/__init__.py", "").write("pkg/items.py", ITEMS);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d("pkg/items.py", 11, "stored", "stored->builtins.print"),
                d("pkg/items.py", 16, "displayed", "displayed->builtins.print"),
                d(
                    "pkg/items.py",
                    22,
                    "made_by_dict",
                    "made_by_dict->builtins.print"
                ),
                d(
                    "pkg/items.py",
                    29,
                    "at_a_position",
                    "at_a_position->builtins.print"
                ),
                d(
                    "pkg/items.py",
                    36,
                    "on_one_branch",
                    "on_one_branch->json.dump"
                ),
                d("pkg/items.py", 42, "tied", "tied->builtins.print"),
                d(
                    "pkg/items.py",
                    53,
                    "shows_returned",
                    "returned->builtins.print"
                ),
                d("pkg/items.py", 58, "element", "element->builtins.print"),
            ],
            "{version}"
        );
    }
}

/// A choice between a listing of one directory and a deeper one, sorted by the entry's name, is
/// decided per branch: names differ among the entries of one directory, so that branch's order
/// ends at the sort, while names may tie across the directories of `rglob` or `**`, whose order
/// a stable sort keeps. Also chosen by an `if` statement, sorted in place, and tested before the
/// sort. Two directories' listings joined into one list may tie names too.
const CHOSEN: &str = r#"from pathlib import Path


def chosen(root: Path, deep: bool) -> None:
    paths = root.rglob("*") if deep else root.iterdir()
    for p in sorted(paths, key=lambda p: p.name):
        print(p.name)


def chosen_by_branch(root: Path, deep: bool) -> None:
    if deep:
        paths = list(root.rglob("*"))
    else:
        paths = list(root.iterdir())
    print([p.name for p in sorted(paths, key=lambda p: p.name)])


def chosen_in_place(root: Path, deep: bool) -> None:
    paths = list(root.glob("**/*.json")) if deep else list(root.glob("*.json"))
    paths.sort(key=lambda p: p.name)
    print([p.name for p in paths])


def joined(a: Path, b: Path) -> None:
    paths = list(a.iterdir()) + list(b.iterdir())
    print([p.name for p in sorted(paths, key=lambda p: p.name)])


def chosen_and_tested(root: Path, deep: bool) -> None:
    paths = list(root.rglob("*")) if deep else list(root.iterdir())
    if paths:
        print([p.name for p in sorted(paths, key=lambda p: p.name)])
"#;

#[test]
fn a_choice_of_listings_sorted_by_name_is_decided_per_branch() {
    let p = Project::new("eff112_chosen");
    p.write("pkg/__init__.py", "")
        .write("pkg/chosen.py", CHOSEN);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d("pkg/chosen.py", 5, "chosen", "chosen->builtins.print"),
                d(
                    "pkg/chosen.py",
                    12,
                    "chosen_by_branch",
                    "chosen_by_branch->builtins.print"
                ),
                d(
                    "pkg/chosen.py",
                    19,
                    "chosen_in_place",
                    "chosen_in_place->builtins.print"
                ),
                d("pkg/chosen.py", 25, "joined", "joined->builtins.print"),
                d("pkg/chosen.py", 25, "joined", "joined->builtins.print"),
                d(
                    "pkg/chosen.py",
                    30,
                    "chosen_and_tested",
                    "chosen_and_tested->builtins.print"
                ),
            ],
            "{version}"
        );
        // On the lines holding both branches, the deeper listing is the one reported.
        let columns: Vec<u64> = (diags.iter())
            .filter(|d| {
                d["rule_code"] == "EFF112" && [5, 19, 30].contains(&d["line"].as_u64().unwrap())
            })
            .map(|d| d["column"].as_u64().unwrap())
            .collect();
        assert_eq!(columns, vec![13, 18, 18], "{version}");
    }
}

/// The key a report names: a variable of the enclosing function (`key`) and a name read before
/// it is bound (`k`); a lambda with a second, defaulted parameter is not proven to tell the
/// elements apart, not even on the names of one directory; a lambda whose tuple ends with the
/// element is, also with a conditional expression in it. An output reached past a tying sort and
/// also without one is reported once, without the key. A list given as a parameter, also
/// copied, is not proven to hold the entries of one directory.
const KEY_SHAPES: &str = r#"import sys
from collections.abc import Callable
from pathlib import Path


def printer(key: Callable[[str], str]) -> Callable[[list[str]], None]:
    def show(names: list[str]) -> None:
        sys.stdout.write(", ".join(sorted(set(names), key=key)))

    return show


def unbound(names: list[str]) -> None:
    sys.stdout.write(", ".join(sorted(set(names), key=k)))
    k = str.lower


def folded(names: list[str], fold: bool) -> None:
    sys.stdout.write(", ".join(sorted(set(names), key=lambda n: (n.lower() if fold else n, n))))


def by_suffix(directory: Path, suffix: str) -> None:
    files = sorted(directory.iterdir(), key=lambda p, suffix=suffix: p.name.endswith(suffix))
    sys.stdout.write(", ".join(str(p) for p in files))


def either(names: list[str], plain: bool) -> None:
    unique = list({n.strip() for n in names})
    shown = unique if plain else sorted(unique, key=len)
    sys.stdout.write(", ".join(shown))


def by_name(found: list[Path]) -> str:
    return ", ".join(str(p) for p in sorted(found, key=lambda p: p.name))


def by_name_copied(found: list[Path]) -> str:
    return ", ".join(str(p) for p in sorted(list(found), key=lambda p: p.name))


def main() -> None:
    sys.stdout.write(by_name(list(Path().rglob("*.json"))))
    sys.stdout.write(by_name_copied(list(Path().rglob("*.json"))))
"#;

#[test]
fn the_key_a_report_names_and_the_keys_not_proven_to_tell_apart() {
    let p = Project::new("eff112_key_shapes");
    p.write("pkg/__init__.py", "")
        .write("pkg/keys.py", KEY_SHAPES);
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(
            found(&diags),
            vec![
                d(
                    "pkg/keys.py",
                    8,
                    "printer.<locals>.show",
                    "printer.<locals>.show->sys.stdout.write"
                ),
                d("pkg/keys.py", 14, "unbound", "unbound->sys.stdout.write"),
                d(
                    "pkg/keys.py",
                    23,
                    "by_suffix",
                    "by_suffix->sys.stdout.write"
                ),
                d("pkg/keys.py", 28, "either", "either->sys.stdout.write"),
                d("pkg/keys.py", 42, "main", "main->sys.stdout.write"),
                d("pkg/keys.py", 43, "main", "main->sys.stdout.write"),
            ],
            "{version}"
        );
    }
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let message = |line: u64| {
        let d = (diags.iter())
            .find(|d| d["rule_code"] == "EFF112" && d["line"] == line)
            .expect("reported");
        d["message"].as_str().unwrap().to_owned()
    };
    assert!(message(8).contains("(line 8): ties of `key` keep the set's order"));
    assert!(message(14).contains("(line 14): ties of `k` keep the set's order"));
    assert!(message(23).contains("(line 24): ties of the sort's key keep the listing's order"));
    assert!(message(28).contains("(line 30): it changes between runs"));
}

const RAISED: &str = r#"import warnings


class Error(Exception):
    """The project's error; the command line prints its message."""


class SubError(Error):
    pass


class Shown(Exception):
    def __str__(self) -> str:
        return "shown"


def _listed(names: set[str]) -> str:
    return ", ".join(names)


def builtin_sink(names: list[str]) -> None:
    raise ValueError("unknown: " + _listed(set(names)))


def project_sink(names: list[str]) -> None:
    raise Error("unknown: " + _listed(set(names)))


def derived_sink(names: list[str]) -> None:
    raise SubError("unknown: " + _listed(set(names)))


def shown_sink(names: list[str]) -> None:
    raise Shown("unknown: " + _listed(set(names)))


def warning_sink(names: list[str]) -> None:
    warnings.warn("unknown: " + _listed(set(names)), stacklevel=2)


def fine(names: list[str]) -> None:
    raise Error("unknown: " + ", ".join(sorted(set(names))))
"#;

/// The message of a raised exception of a project class whose bases reach a builtin exception
/// is an output as `ValueError`'s is, unless the class defines `__str__`; a warning's text is
/// one under `set-order-output-warnings`, which takes a boolean only.
#[test]
fn project_exceptions_and_warnings_under_the_setting_are_outputs() {
    let p = Project::new("eff112_raised");
    p.write("pkg/__init__.py", "").write("pkg/order.py", RAISED);
    let without = vec![
        d(
            "pkg/order.py",
            22,
            "builtin_sink",
            "_listed->builtins.ValueError",
        ),
        d(
            "pkg/order.py",
            26,
            "project_sink",
            "_listed->pkg.order.Error",
        ),
        d(
            "pkg/order.py",
            30,
            "derived_sink",
            "_listed->pkg.order.SubError",
        ),
    ];
    for version in ["py311", "py312"] {
        let diags = diagnostics(
            &p,
            &["--extend-select", "EFF112", "--target-version", version],
        );
        assert_eq!(found(&diags), without, "{version}");
    }
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let raised = diags
        .iter()
        .find(|d| d["rule_code"] == "EFF112" && d["line"] == 26)
        .expect("the project exception's message is reported");
    assert!(
        raised["message"]
            .as_str()
            .unwrap()
            .contains("reaches the message of a raised `Error` (line 26)")
    );
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nset-order-output-warnings = true\n",
    );
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let mut with = without.clone();
    with.push(d(
        "pkg/order.py",
        38,
        "warning_sink",
        "_listed->warnings.warn",
    ));
    assert_eq!(found(&diags), with);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nset-order-output-warnings = \"yes\"\n",
    );
    let (code, stdout, stderr) = p.check(&["--extend-select", "EFF112"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(stderr.contains("set-order-output-warnings"), "{stderr}");
}

#[test]
fn a_report_names_where_the_order_is_taken_and_the_calls_to_the_output() {
    let p = project("eff112_messages");
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let at = |path: &str, line: u64, target: &str| {
        diags
            .iter()
            .find(|d| d["path"] == path && d["line"] == line && d["target"] == target)
            .unwrap_or_else(|| panic!("no EFF112 at {path}:{line}: {diags:#?}"))
    };
    let components = at("pkg/flow.py", 23, "components->json.dumps");
    assert_eq!(
        components["message"],
        "the order of a set of strings, taken by iterating a set at line 19 in `components`, reaches `json.dumps` (line 23): it changes between runs, as string hashes are randomized per process"
    );
    assert_eq!(components["severity"], "warning");
    assert_eq!(components["certainty"], "heuristic");
    let related: Vec<(u64, &str)> = components["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["line"].as_u64().unwrap(), r["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        related,
        vec![
            (19, "`components` takes the order of a set here"),
            (
                23,
                "`write_components` calls `pkg.flow.components`, which returns it"
            ),
            (23, "`write_components` writes it with `json.dumps`"),
        ]
    );
    assert!(
        components["help"]
            .as_str()
            .unwrap()
            .contains("sorted(names, key=lambda n: (n.lower(), n))")
    );
    // Handed down to a writer: through the call, with the writer's own call.
    let handed = at("pkg/shapes.py", 47, "handed->json.dumps");
    assert!(
        handed["message"]
            .as_str()
            .unwrap()
            .contains("reaches `json.dumps` (line 14) through `pkg.writers.save_json`")
    );
    assert_eq!(
        handed["related"][1]["message"],
        "`handed` calls `pkg.writers.save_json`"
    );
    // A raised exception's message.
    assert!(
        at("pkg/shapes.py", 83, "listed->builtins.ValueError")["message"]
            .as_str()
            .unwrap()
            .contains("reaches the message of a raised `ValueError` (line 51)")
    );
    // A pick.
    assert!(
        at("pkg/shapes.py", 91, "first->pathlib.Path.write_text")["message"]
            .as_str()
            .unwrap()
            .contains("taken by iterating a set at line 21 in `first`")
    );
}

/// A baseline entry keys a report by the function taking the order and the output, never by a
/// line: a comment above the place the order is taken leaves the entry matching. An entry that
/// names the line, as earlier releases keyed it, takes the new key in `heki baseline upgrade`.
#[test]
fn a_baseline_entry_stays_matched_when_its_lines_move() {
    let p = Project::new("eff112_baseline_lines");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
         [tool.heki.lint]\nselect = [\"EFF112\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/flow.py", FLOW);
    let (code, stdout, stderr) = p.check(&["--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let recorded = p.read("base.toml");
    assert!(
        recorded.contains(
            "{ rule_code = \"EFF112\", path = \"pkg/flow.py\", qualname = \"write_components\", target = \"components->json.dumps\", heuristic = 1 }"
        ),
        "{recorded}"
    );
    let moved = FLOW.replacen(
        "def components(",
        "# The schemas a schema refers to.\ndef components(",
        1,
    );
    p.write("pkg/flow.py", &moved);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "the entries still match:\n{stdout}{stderr}");

    let running = format!("written-by = \"{}\"", env!("CARGO_PKG_VERSION"));
    let earlier = (recorded.replace(&running, "written-by = \"0.1.0\"")).replace(
        "\"components->json.dumps\"",
        "\"components:20->json.dumps\"",
    );
    p.write("base.toml", &earlier);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stderr}");
    let (code, stdout, stderr) = p.heki(&["baseline", "upgrade", "--heuristic"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let changes = (stderr.lines())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>();
    assert!(
        changes.contains(&"re-keyed, target changed: EFF112 1".to_owned()),
        "{stderr}"
    );
    assert!(
        p.read("base.toml")
            .contains("target = \"components->json.dumps\""),
        "{}",
        p.read("base.toml")
    );
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// A writer the configuration adds: a project's own sorting switch of a library call, and a
/// library writer the catalog does not list.
#[test]
fn the_configuration_adds_writers() {
    let p = project("eff112_configured");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"yaml.safe_dump\"\nwrites-in-order = { arg = 0, param = \"data\" }\n",
    );
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    // `yaml.safe_dump` no longer sorts: `handed_yaml` is reported too.
    assert!(
        found(&diags)
            .iter()
            .any(|(path, line, _, _)| path == "pkg/shapes.py" && *line == 59)
    );
}

#[test]
fn the_rule_is_opt_in() {
    let p = project("eff112_opt_in");
    assert!(found(&diagnostics(&p, &[])).is_empty());
    assert!(found(&diagnostics(&p, &["--select", "EFF"])).is_empty());
    assert_eq!(
        found(&diagnostics(&p, &["--select", "set-order-output"])),
        expected()
    );
}

#[test]
fn heki_rule_explains_it() {
    let p = Project::new("eff112_rule");
    let (code, stdout, _) = p.heki(&["rule", "EFF112", "--full"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("set-order-output"));
    assert!(stdout.contains("Writes in order"));
    assert!(stdout.contains("experimental"));
}

/// A project function returning a project exception is a call like any other: its argument is
/// a message only where the function puts it into one (`make_error` ignores it); a call of the
/// class, also through its module, constructs one.
const ERROR_FACTORY: &str = r#"from pkg import errs
from pkg.errs import Failure


def _listed(names: set[str]) -> str:
    return ", ".join(names)


def make_error(message: str) -> Failure:
    return Failure("constant")


def factory(names: list[str]) -> None:
    raise make_error(_listed(set(names)))


def constructed(names: list[str]) -> None:
    raise Failure(_listed(set(names)))


def through_module(names: list[str]) -> None:
    raise errs.Failure(_listed(set(names)))
"#;

#[test]
fn an_exception_from_a_factory_ignoring_its_argument_is_not_reported() {
    let p = Project::new("eff112_error_factory");
    p.write("pkg/__init__.py", "")
        .write("pkg/errs.py", "class Failure(ValueError):\n    pass\n")
        .write("pkg/factory.py", ERROR_FACTORY);
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/factory.py",
                18,
                "constructed",
                "_listed->pkg.errs.Failure"
            ),
            d(
                "pkg/factory.py",
                22,
                "through_module",
                "_listed->pkg.errs.Failure"
            ),
        ]
    );
}

/// The paths a listing names below `/proc` only through a call keeping its first argument and
/// with no absolute part joined to it; a filter's result assigned to a local is still only
/// tested.
const LISTED_PATHS: &str = r#"import os
from pathlib import Path


def parent_of_proc() -> None:
    print(os.listdir(os.path.dirname("/proc")))


def cwd_of(pid: str) -> None:
    print(os.listdir(os.readlink(os.path.join("/proc", pid, "cwd"))))


def joined_absolute() -> None:
    print(os.listdir(os.path.join("/proc", "/etc")))


def divided_absolute() -> None:
    print([p.name for p in (Path("/proc") / "/etc").iterdir()])


def fds(pid: str) -> None:
    print(os.listdir(os.path.join("/proc", pid, "fd")))


def filtered(directory: Path) -> None:
    for p in directory.iterdir():
        keep = p.is_file()
        if keep:
            print(p.name)
"#;

#[test]
fn listings_named_through_other_calls_and_filters_in_locals_are_reported() {
    let p = Project::new("eff112_listed_paths");
    p.write("pkg/__init__.py", "")
        .write("pkg/paths.py", LISTED_PATHS);
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/paths.py",
                6,
                "parent_of_proc",
                "parent_of_proc->builtins.print"
            ),
            d("pkg/paths.py", 10, "cwd_of", "cwd_of->builtins.print"),
            d(
                "pkg/paths.py",
                14,
                "joined_absolute",
                "joined_absolute->builtins.print"
            ),
            d(
                "pkg/paths.py",
                18,
                "divided_absolute",
                "divided_absolute->builtins.print"
            ),
            d("pkg/paths.py", 26, "filtered", "filtered->builtins.print"),
        ]
    );
}

/// A pick handed to a project writer is written as the whole value is, as where it is taken
/// (`save(list(set(names))[0], path)`); one handed to a helper raising it in a builtin
/// exception's message names one element only.
const PICKED_HANDED: &str = r#"from pathlib import Path


def save(value: str, path: Path) -> None:
    path.write_text(value)


def fail(value: str) -> None:
    raise ValueError(value)


def first(names: list[str], path: Path) -> None:
    save(list(set(names))[0], path)


def check(names: list[str]) -> None:
    fail(list(set(names))[0])
"#;

#[test]
fn a_pick_handed_to_a_project_writer_is_reported() {
    let p = Project::new("eff112_picked_handed");
    p.write("pkg/__init__.py", "")
        .write("pkg/picked.py", PICKED_HANDED);
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    assert_eq!(
        found(&diags),
        vec![d(
            "pkg/picked.py",
            13,
            "first",
            "first->pathlib.Path.write_text"
        )]
    );
}

/// Tuple displays are records: each item keeps its place, in the function building one and in
/// the callers of one returning it (two calls deep, the order at one place and a parameter at
/// another). An item read at another place than the order's is silent, and the order's item,
/// the whole tuple, a pick from a list, a tuple returned as a list on another path, and text
/// holding the set's letters are reported. A call's result written whole through a writer and
/// read item by item gives one report, by the shortest way to an output. The items of a result
/// sorted in place hold no order, and those of one sorted by a key that may tie keep a tie's.
const RECORDS: &str = r#"from pathlib import Path

SYMBOLS = frozenset("abcdefgh")


def parse(used: str, operands: list[int]):
    unused = list(SYMBOLS - set(used))
    subs = "".join(unused)[-2:] + used
    return subs, used, operands


def path_of(used: str, operands: list[int]):
    subs, _, ops = parse(used, operands)
    steps = subs.split(",")
    return (ops, steps)


def run(operands: list[int]) -> int:
    ops, steps = path_of("ij", operands)
    return ops[0]


def show(operands: list[int]) -> None:
    print(run(operands))


def show_steps(operands: list[int]) -> None:
    ops, steps = path_of("ij", operands)
    print(steps)


def show_subs(operands: list[int]) -> None:
    print(parse("ij", operands)[0])


def show_used(operands: list[int]) -> None:
    print(parse("ij", operands)[1])


def show_whole(operands: list[int]) -> None:
    print(parse("ij", operands))


def local_other(used: str, operands: list[int]) -> None:
    unused = list(SYMBOLS - set(used))
    record = ("".join(unused), operands)
    names, ops = record
    print(ops, record[1], record[-1])


def local_names(used: str, operands: list[int]) -> None:
    unused = list(SYMBOLS - set(used))
    record = ("".join(unused), operands)
    names, ops = record
    Path("names.txt").write_text(record[0] + names)


def names_list(used: str) -> list[str]:
    return list(SYMBOLS - set(used))


def show_first(used: str) -> None:
    first, second = names_list(used)
    print(second)


def mixed(used: str, flat: bool):
    unused = list(SYMBOLS - set(used))
    if flat:
        return unused
    return unused, used


def show_mixed(used: str) -> None:
    a, b = mixed(used, True)
    print(b)


def pair(names: list[str], count: int):
    return names, count


def show_count(used: str) -> None:
    names, count = pair(list(SYMBOLS - set(used)), 2)
    print(count)


def show_names(used: str) -> None:
    names, count = pair(list(SYMBOLS - set(used)), 2)
    print(names)


def letters(used: str, other: set[str]) -> None:
    unused = list(SYMBOLS - set(used))
    axes = "".join(unused[:2])
    print(axes + "".join(sorted(other)))


def ignore(names: list[str]) -> None:
    return None


def write(path: Path, value: object) -> None:
    path.write_text(str(value))


def both(used: str, path: Path) -> None:
    names = names_list(used)
    ignore(names)
    write(path, names)
    first, second = names
    print(first)
    print(second)


def show_sorted(used: str) -> None:
    names = names_list(used)
    names.sort()
    print(names[0])
    first, second = names
    print(second)


def show_sorted_by_length(used: str) -> None:
    names = names_list(used)
    names.sort(key=len)
    print(names[0])
"#;

#[test]
fn tuple_items_keep_their_places() {
    let p = Project::new("eff112_records");
    p.write("pkg/__init__.py", "")
        .write("pkg/records.py", RECORDS);
    let diags = diagnostics(&p, &["--extend-select", "EFF112"]);
    let r = "pkg/records.py";
    assert_eq!(
        found(&diags),
        vec![
            d(r, 28, "show_steps", "parse->builtins.print"),
            d(r, 33, "show_subs", "parse->builtins.print"),
            d(r, 41, "show_whole", "parse->builtins.print"),
            d(r, 52, "local_names", "local_names->pathlib.Path.write_text"),
            d(r, 63, "show_first", "names_list->builtins.print"),
            d(r, 75, "show_mixed", "mixed->builtins.print"),
            d(r, 89, "show_names", "show_names->builtins.print"),
            d(r, 94, "letters", "letters->builtins.print"),
            d(r, 108, "both", "names_list->builtins.print"),
            d(
                r,
                125,
                "show_sorted_by_length",
                "names_list->builtins.print"
            ),
        ]
    );
}
