//! `MUT112` (`conditional-ownership-mutation`) end to end: a value that is a new object on one
//! path and borrowed state on another, then changed in place. The shapes (`p or []`, a
//! conditional expression, `d.get(k, {})`, `getattr(o, n, {})`, an `if` rebinding, a callee
//! returning a memo or its argument, a closure changing the enclosing function's value, a
//! parameter tested for `None` and stored on `self`, a value stored on `self` that another
//! method changes), changes through helpers and across modules, every exclusion, the opt-in
//! selection, `heki rule`, and the incremental LSP server.

mod common;

use common::Project;
use common::lsp::{Lsp, codes, uri};
use serde_json::{Value, json};

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, qualname, target)` of every `MUT112` diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == "MUT112")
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

fn at<'v>(diags: &'v [Value], path: &str, line: u64) -> &'v Value {
    diags
        .iter()
        .find(|d| d["path"] == path && d["line"] == line)
        .unwrap_or_else(|| panic!("no diagnostic at {path}:{line}: {diags:#?}"))
}

fn message(diag: &Value) -> &str {
    diag["message"].as_str().unwrap()
}

/// `(path, line)` of a diagnostic's related locations.
fn related(diag: &Value) -> Vec<(String, u64)> {
    diag["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["path"].as_str().unwrap().to_owned(),
                r["line"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// Each function changes in place a value that is new on one path and borrowed on another.
const SHAPES: &str = r#"import typing


def scopes_or_empty(scopes=None):
    use = scopes or []
    use.extend(["read"])
    return use


def merged(defaults, extra):
    options = dict(defaults, **extra) if extra else defaults
    options.setdefault("priority", 0)
    return options


def entry(registry, key):
    seen = registry.get(key, {})
    seen["hits"] = 1


def tags_of(obj):
    tags = getattr(obj, "tags", [])
    tags.append("x")


def rebound(shared, fresh):
    x = shared
    if fresh:
        x = []
    x.append(1)


def cast_back(shared, fresh):
    x = [] if fresh else typing.cast(list, shared)
    x += [1]
    x.sort()


GLOBAL_TAGS = []


def global_or_new(fresh):
    tags = [] if fresh else GLOBAL_TAGS
    tags.append("x")


def add_default(items):
    items.append("default")


def through_helper(items=None):
    chosen = items or []
    add_default(chosen)
    return chosen


class Conn:
    def __init__(self, retry_on_error=None, retry_on_timeout=False):
        if retry_on_error is None:
            retry_on_error = []
        if retry_on_timeout:
            retry_on_error.append(TimeoutError)
        self.retry_on_error = retry_on_error


def autoretry(task, **options):
    retry_kwargs = options.get("retry_kwargs", getattr(task, "retry_kwargs", {}))

    def run(*args):
        retry_kwargs["countdown"] = 1
        return task.retry(*args, **retry_kwargs)

    task.run = run


def drop_task_id(defaults, extra):
    options = dict(defaults, **extra) if extra else defaults
    options.pop("task_id", None)
"#;

/// A class whose memo another module's caller changes, and a function returning its argument
/// on one path: the callers are in `callers.py`.
const SOURCES: &str = r#"class Task:
    _exec_options = None

    def _get_exec_options(self):
        if self._exec_options is None:
            self._exec_options = {"queue": "default"}
        return self._exec_options

    def exec_options(self):
        return self._get_exec_options()


def prepare(config):
    if config is None:
        return {}
    if not isinstance(config, dict):
        config = {k: getattr(config, k) for k in dir(config)}
    return config


def prepare_twice(config):
    return prepare(config)


def fresh_copy(config):
    return dict(config)
"#;

const CALLERS: &str = r#"from pkg.sources import Task, fresh_copy, prepare, prepare_twice


class Job(Task):
    def apply_async(self, **options):
        preopts = self.exec_options()
        options = dict(preopts, **options) if options else preopts
        options.setdefault("ignore_result", True)
        return options


class Wrapper:
    def __init__(self, config, check=True):
        if check:
            self.config_dict = prepare_twice(config)
        else:
            self.config_dict = config
        self.copied = fresh_copy(config) if check else {}

    def core_config(self):
        config = self.config_dict
        config["validate_by_name"] = True
        self.copied["seen"] = True


def configure(config):
    cfg = prepare(config)
    cfg["debug"] = True
    return cfg
"#;

#[test]
fn mut112_conditional_ownership_shapes() {
    let p = Project::new("mut112_shapes");
    p.write("pkg/__init__.py", "")
        .write("pkg/shapes.py", SHAPES)
        .write("pkg/sources.py", SOURCES)
        .write("pkg/callers.py", CALLERS);
    // Opt-in: nothing without the selection.
    assert!(found(&diagnostics(&p, &[])).is_empty());
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    let (s, c) = ("pkg/shapes.py", "pkg/callers.py");
    assert_eq!(
        found(&diags),
        vec![
            d(c, 8, "Job.apply_async", "options"),
            d(c, 15, "Wrapper.__init__", "self.config_dict"),
            d(c, 28, "configure", "cfg"),
            d(s, 6, "scopes_or_empty", "use"),
            d(s, 12, "merged", "options"),
            d(s, 18, "entry", "seen"),
            d(s, 23, "tags_of", "tags"),
            d(s, 30, "rebound", "x"),
            d(s, 35, "cast_back", "x"),
            d(s, 44, "global_or_new", "tags"),
            d(s, 53, "through_helper", "chosen"),
            d(s, 62, "Conn.__init__", "retry_on_error"),
            d(s, 70, "autoretry.<locals>.run", "retry_kwargs"),
            d(s, 78, "drop_task_id", "options"),
        ]
    );
    assert_eq!(
        message(at(&diags, s, 6)),
        "`scopes_or_empty` changes `use` in place, which is a new object on one path and the parameter `scopes` on another"
    );
    assert_eq!(
        diags[0]["help"].as_str().unwrap(),
        "copy the borrowed value before changing it (`list(...)`, `dict(...)`, `.copy()`), so that every path changes an object of its own"
    );
    // A callee returning a memo, through a wrapper in another module: the message names the
    // function the caller calls.
    assert_eq!(
        message(at(&diags, c, 8)),
        "`Job.apply_async` changes `options` in place, which is a new object on one path and what `Task.exec_options` returns on another"
    );
    assert_eq!(
        message(at(&diags, s, 18)),
        "`entry` changes `seen` in place, which is a new object on one path and an element of the parameter `registry` on another"
    );
    assert_eq!(
        message(at(&diags, s, 23)),
        "`tags_of` changes `tags` in place, which is a new object on one path and the attribute `tags` on another"
    );
    assert_eq!(
        message(at(&diags, s, 44)),
        "`global_or_new` changes `tags` in place, which is a new object on one path and the global `GLOBAL_TAGS` on another"
    );
    // A helper changing its argument: the call is reported, with the helper.
    let helper = at(&diags, s, 53);
    assert_eq!(related(helper), vec![(s.to_owned(), 53)]);
    assert!(
        helper["related"][0]["message"]
            .as_str()
            .unwrap()
            .ends_with("calls `pkg.shapes.add_default`"),
        "{helper:#}"
    );
    // A closure changes the enclosing function's value.
    assert_eq!(
        message(at(&diags, s, 70)),
        "`autoretry.<locals>.run` changes `retry_kwargs` in place, which is a new object on one path and an element of the parameter `options` on another"
    );
    // The value stored on `self` and changed by another method: reported at the store, with the
    // change.
    let stored = at(&diags, c, 15);
    assert_eq!(
        message(stored),
        "`Wrapper.__init__` stores in `self.config_dict` a value that is a new object on one path and the parameter `config` on another, and `Wrapper.core_config` changes it in place"
    );
    assert_eq!(
        stored["help"].as_str().unwrap(),
        "store a copy of the borrowed value (`list(...)`, `dict(...)`, `.copy()`), so that the instance owns what its methods change"
    );
    assert_eq!(related(stored), vec![(c.to_owned(), 22)]);
}

/// More sources of borrowed state and of new objects, one function each.
const MORE: &str = r#"import functools

import numpy as np


class Opts:
    def __init__(self):
        self._items = []
        self.options = {}

    @property
    def items(self):
        return self._items


def from_attribute(holder, extra):
    opts = holder.options if not extra else {}
    opts["x"] = 1


def from_slice(rows, copy):
    x = rows[:] if copy else rows
    x.append(1)


def view_or_new(arr: np.ndarray, flag):
    x = arr[:] if flag else []
    y = x if flag else [0]
    y[0] = 1


def named_getattr(obj, flag):
    tags = getattr(obj, "tags") if flag else []
    tags.append("x")


def from_property(o: Opts, flag):
    items = o.items if flag else []
    items.append(1)


def first(rows):
    return rows[0]


def first_of(rows):
    return first(rows)


def element_returned(rows, flag):
    x = first_of(rows) if flag else []
    x.append(1)


@functools.lru_cache
def cached():
    return []


def from_cache(flag):
    x = cached() if flag else []
    x.append(1)


def packed(**kw):
    return kw


def packed_item(**kw):
    return kw["x"]


def from_packed(shared, flag):
    x = packed(a=1) if flag else shared
    x["k"] = 1


def from_packed_item(flag):
    x = packed_item(x=[]) if flag else []
    x.append(1)


def registry_rows():
    global ROWS
    rows = []
    ROWS = rows
    return rows


def from_registry(flag):
    x = registry_rows() if flag else []
    x.append(1)


def stored_globally(flag):
    global LAST
    rows = []
    LAST = rows
    x = rows if flag else []
    x.append(1)


def outer_cell(flag):
    acc = None

    def inner():
        nonlocal acc
        fresh = []
        acc = fresh
        x = fresh if flag else []
        x.append(1)

    return inner


def unseeded(fetch):
    data = fetch()

    def inner():
        x = data or {}
        x["k"] = 1

    return inner


if np:
    def choose(rows):
        return []
else:
    def choose(rows):
        return rows


def from_duplicate(rows):
    x = choose(rows)
    if not x:
        x = []
    x.append(1)


def from_comprehension(given, copy):
    rows = [r for r in given] if copy else given
    rows.append(1)


def defaulted_tags(obj):
    return getattr(obj, "tags", [])


def from_defaulted_tags(obj):
    x = defaulted_tags(obj)
    x.append(1)


DEFAULT_ROWS = []


def head_of(*rows):
    return rows[0]


def head_default():
    return head_of(DEFAULT_ROWS)


def from_head_default(flag):
    x = head_default() if flag else []
    x.append(1)


def unnamed_default(options, x):
    options.get("tags", []).append(x)


def unrelated_identity(shared, a, b):
    x = shared
    if a is b:
        x = []
    x.append(1)
"#;

#[test]
fn mut112_more_sources_and_returns() {
    let p = Project::new("mut112_more");
    p.write("pkg/__init__.py", "").write("pkg/more.py", MORE);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let m = "pkg/more.py";
    let expected = vec![
        d(m, 18, "from_attribute", "opts"),
        d(m, 23, "from_slice", "x"),
        d(m, 29, "view_or_new", "y"),
        d(m, 34, "named_getattr", "tags"),
        d(m, 39, "from_property", "items"),
        d(m, 52, "element_returned", "x"),
        d(m, 62, "from_cache", "x"),
        d(m, 75, "from_packed", "x"),
        d(m, 80, "from_packed_item", "x"),
        d(m, 92, "from_registry", "x"),
        d(m, 100, "stored_globally", "x"),
        d(m, 111, "outer_cell.<locals>.inner", "x"),
        d(m, 121, "unseeded.<locals>.inner", "x"),
        d(m, 138, "from_duplicate", "x"),
        d(m, 143, "from_comprehension", "rows"),
        d(m, 152, "from_defaulted_tags", "x"),
        d(m, 168, "from_head_default", "x"),
        d(m, 172, "unnamed_default", "a value"),
        d(m, 179, "unrelated_identity", "x"),
    ];
    assert_eq!(found(&diags), expected, "{diags:#?}");
    // A change of a value without a name (a call's result) names no variable.
    assert_eq!(
        message(at(&diags, m, 172)),
        "`unnamed_default` changes a value in place, which is a new object on one path and an element of the parameter `options` on another"
    );
    for (line, borrow) in [
        (18, "the attribute `options`"),
        (29, "the parameter `arr`"),
        (34, "the attribute `tags`"),
        (39, "what `Opts.items` returns"),
        (52, "an element of the parameter `rows`"),
        (62, "what `cached` returns"),
        (75, "the parameter `shared`"),
        (80, "what `packed_item` returns"),
        (92, "what `registry_rows` returns"),
        (100, "the global `LAST`"),
        (111, "the enclosing function's `acc`"),
        (121, "the enclosing function's `data`"),
        // A callee returning an attribute of its parameter or a default: part of the caller's
        // parameter.
        (152, "an element of the parameter `obj`"),
        // A callee returning what its `*args` holds: the caller's global.
        (168, "what `head_default` returns"),
        // An `is` test of two other values leaves the borrowed path.
        (179, "the parameter `shared`"),
    ] {
        assert!(
            message(at(&diags, m, line)).ends_with(&format!("{borrow} on another")),
            "{line}: {}",
            message(at(&diags, m, line))
        );
    }
    // Python 3.11 builds a comprehension in a function of its own: its result is new too.
    let py311 = diagnostics(&p, &["--select", "MUT112", "--target-version", "py311"]);
    assert_eq!(found(&py311), expected);
}

/// None of these is reported.
const NOT_REPORTED: &str = r#"def accumulate(node, out=None):
    if out is None:
        out = []
    out.append(node)
    for child in node.children:
        accumulate(child, out)
    return out


def accumulate_expr(node, out=None):
    out = [] if out is None else out
    out.append(node)
    return out


def both_new(flag):
    x = [] if flag else [0]
    x.append(1)


def copied_first(scopes=None):
    use = scopes or []
    use = list(use)
    use.append(1)


def changes_below(rows=None):
    use = rows or []
    use[0].append(1)


def only_read(scopes=None):
    use = scopes or []
    return len(use)


def keep_stored(table, key):
    rows = table.get(key)
    if rows is None:
        rows = table[key] = []
    rows.append(key)


def new_returned():
    return []


def from_new_callee(given, flag):
    rows = given if flag else new_returned()
    return rows


def rebinding(scopes=None):
    use = scopes or []
    use = use + ["x"]
    return use


class Holder:
    def __init__(self, items=None):
        self.items = list(items or [])
        self.cache = {} if items is None else items
        self._memo = items or {}

    def again(self):
        self.items = self.items or []
        self.items.append(1)

    def fill(self, key):
        self.cache[key] = 1
        self._memo[key] = 1

    def in_method(self, other):
        target = self if other is None else other
        target.items.append(1)


class Plain:
    def __init__(self, items=None):
        self.items = items or []

    def size(self):
        return len(self.items)


def attribute_store(node, flag):
    target = node if flag else Plain()
    target.items = []


def append_rows(rows):
    rows[0].append(1)


def below_through_helper(rows=None):
    use = rows or []
    append_rows(use)


def remove_from_default(table, name):
    table.get("properties", {}).pop(name, None)
    found = table.get("required", [])
    del found[0]


def copy_on_write(child, drop):
    result = child
    for field in drop:
        if result is child:
            result = child.copy()
        result.pop(field)
    return result


def copy_on_write_attr(node, keys):
    kwargs = node.kwargs
    for key in keys:
        if kwargs is node.kwargs:
            kwargs = kwargs.copy()
        kwargs[key] = 1


def default_in_loop(values, members=None):
    for i, v in enumerate(values):
        if members is None:
            members = list(values)
        members[i] = v
    return members


def picked(flag, shared):
    local = []
    (local if flag else shared).append(1)
    return local


def forever(items):
    current = items
    while True:
        current = []
        if len(current) < 3:
            break
    current.append(1)


def settled_by_setattr(namespace):
    current = getattr(namespace, "overrides", None) or []
    current.append("x")
    setattr(namespace, "overrides", current)


def stored_new(table, key):
    rows = table.get(key)
    if rows is None:
        rows = []
        table.setdefault(key, rows)
    rows.append(key)


def element_of_new(paths):
    root = []
    for p in paths:
        branch = root
        branch = find_or_add(branch, p)
        branch.append(p)
    return root


def both_new_then_stored(flag, target, value):
    extra = {} if flag else {"value": value}
    extra.update(value)
    target.extra = extra


def memo_by_key(table, key):
    rows = table.get(key) or []
    table[key] = rows
    rows.append(key)


def counter(start=None):
    total = start or 0
    total += 1
    return total


def keep(fn):
    return fn


@keep
def decorated(rows):
    return rows


def from_decorated(rows, flag):
    x = decorated(rows) if flag else []
    x.append(1)


def returns_new_forever(rows):
    current = rows
    while True:
        current = []
        break
    return current


def from_forever(rows, flag):
    x = returns_new_forever(rows) if flag else []
    x.append(1)


def copy_on_write_expr(child, key):
    result = child
    result = child.copy() if result is child else result
    result[key] = 1


def copy_on_write_negated(child, keys):
    result = child
    for key in keys:
        if not result is not child:
            result = child.copy()
        result[key] = 1


def accumulate_negated(node, out=None):
    if not out is None:
        out.append(node)
        return out
    out = [node]
    out.append(node)
    return out


def find_or_add(branch, key):
    for node in branch:
        if key in node:
            return node[key]
    new = []
    branch.append({key: new})
    return new


def copy_on_write_swapped(child, drop):
    result = child
    for field in drop:
        if child is result:
            result = child.copy()
        result.pop(field)
    return result


def copy_on_write_logged(child, keys, log):
    result = child
    for key in keys:
        if result is child:
            result = child.copy()
        else:
            log(result)
        result[key] = 1


def tail(rows):
    return rows[1:]


def from_tail(rows, flag):
    x = tail(rows) if flag else []
    x.append(1)
"#;

#[test]
fn mut112_exclusions() {
    let p = Project::new("mut112_negatives");
    p.write("pkg/__init__.py", "")
        .write("pkg/negatives.py", NOT_REPORTED);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    assert_eq!(found(&diags), vec![], "{diags:#?}");
}

/// The accumulator idiom replaces a parameter with a new object where an `is` test finds it is
/// `None`, on any shape of that side (an `elif`, a conditional expression, an empty side). A
/// new object that test does not select is another path, and a test that replaces nothing
/// (`raise`) leaves the parameter borrowed.
const ACCUMULATORS: &str = r#"def checked_then_chosen(shared, fresh):
    if shared is None:
        raise ValueError("shared is required")
    x = [] if fresh else shared
    x.append(1)


def defaulted_then_chosen(out=None, fresh=False):
    if out is None:
        out = []
    x = [] if fresh else out
    x.append(1)


def accumulate_unless(node, out=None, skip=False):
    if out is None:
        out = []
    elif skip:
        return out
    out.append(node)
    return out


def accumulate_ordered(node, out=None, ordered=False):
    if out is None:
        out = list() if ordered else []
    out.append(node)
    return out


def accumulate_into(node, out=None):
    acc = []
    if out is not None:
        acc = out
    acc.append(node)
    return acc
"#;

#[test]
fn mut112_accumulators_exclude_their_replacements_only() {
    let p = Project::new("mut112_accumulators");
    p.write("pkg/__init__.py", "")
        .write("pkg/accumulators.py", ACCUMULATORS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let a = "pkg/accumulators.py";
    assert_eq!(
        found(&diags),
        vec![
            d(a, 5, "checked_then_chosen", "x"),
            d(a, 12, "defaulted_then_chosen", "x"),
        ],
        "{diags:#?}"
    );
    assert!(message(at(&diags, a, 5)).ends_with("the parameter `shared` on another"));
    assert!(message(at(&diags, a, 12)).ends_with("the parameter `out` on another"));
}

/// Values stored where they borrow from, and in the same attribute of another object. Each read
/// of `self`, of a global, or of a variable of the enclosing function is the same object, and so
/// is a copy of a reference.
const STORED_BACK: &str = r#"CONFIG = None


class Adopted:
    def __init__(self, other):
        self.items = other.items or []

    def add(self, x):
        self.items.append(x)


class Ensured:
    def __init__(self):
        self.items = self.items or []

    def add(self, x):
        self.items.append(x)


def stored_in_another(node, other):
    current = other.overrides or []
    node.overrides = current
    current.append("x")


def set_in_another(namespace, other):
    current = getattr(other, "overrides", None) or []
    setattr(namespace, "overrides", current)
    current.append("x")


def stored_back_through_alias(node):
    alias = node
    current = node.overrides or []
    alias.overrides = current
    current.append("x")


def stored_back_in_global():
    current = CONFIG.overrides or []
    CONFIG.overrides = current
    current.append("x")


def stored_back_by_closure(node):
    def ensure():
        current = node.overrides or []
        node.overrides = current
        current.append("x")

    return ensure
"#;

#[test]
fn mut112_stored_back_only_into_the_same_object() {
    let p = Project::new("mut112_stored_back");
    p.write("pkg/__init__.py", "")
        .write("pkg/stored.py", STORED_BACK);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let s = "pkg/stored.py";
    assert_eq!(
        found(&diags),
        vec![
            d(s, 6, "Adopted.__init__", "self.items"),
            d(s, 23, "stored_in_another", "current"),
            d(s, 29, "set_in_another", "current"),
        ],
        "{diags:#?}"
    );
    assert_eq!(
        message(at(&diags, s, 6)),
        "`Adopted.__init__` stores in `self.items` a value that is a new object on one path and the attribute `items` on another, and `Adopted.add` changes it in place"
    );
}

/// Callees that return borrowed state only where no run gets: after a `while True:` loop that
/// no `break` leaves, or under `if False:`. Their callers' values are new on every path; a
/// `break` makes the return after the loop reachable.
const UNREACHED_RETURNS: &str = r#"import functools


@functools.lru_cache
def cached():
    return []


def ready():
    return True


def new_unless_never(shared):
    if False:
        return shared
    return []


def new_until_ready(shared):
    while True:
        if ready():
            return []
    return shared


def new_until_ready_cached():
    while True:
        if ready():
            return []
    return cached()


def shared_after_break(shared):
    while True:
        if ready():
            break
        return []
    return shared


def use_never(shared):
    x = new_unless_never(shared)
    x.append(1)


def use_until_ready(shared):
    x = new_until_ready(shared)
    x.append(1)


def use_until_ready_cached():
    x = new_until_ready_cached()
    x.append(1)


def use_after_break(shared):
    x = shared_after_break(shared)
    x.append(1)
"#;

#[test]
fn mut112_follows_only_the_returns_a_run_reaches() {
    let p = Project::new("mut112_unreached_returns");
    p.write("pkg/__init__.py", "")
        .write("pkg/returns.py", UNREACHED_RETURNS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let r = "pkg/returns.py";
    assert_eq!(
        found(&diags),
        vec![d(r, 58, "use_after_break", "x")],
        "{diags:#?}"
    );
    assert!(
        message(&diags[0]).ends_with("the parameter `shared` on another"),
        "{}",
        message(&diags[0])
    );
}

/// Callees in another module return what other calls return: an argument that is itself a
/// call's result, through any number of nested calls, an element of a call's result, and a call
/// whose result feeds its own argument in a loop. A nested call of a new object is new.
const NESTED_CALLEES: &str = r#"def identity(x):
    return x


def first(rows):
    return rows[0]


def nested(shared, flag):
    return identity(identity(shared)) if flag else []


def nested_element(rows, flag):
    return first(identity(rows)) if flag else []


def element_of_call(rows, flag):
    return identity(rows)[0] if flag else []


def looped(shared, times):
    x = shared
    for _ in range(times):
        x = identity(x)
    return x if times else []


def fresh_nested(flag):
    return identity(identity([])) if flag else []
"#;

const NESTED_CALLERS: &str = r#"from pkg.nested import element_of_call, fresh_nested, looped, nested, nested_element


def use_nested(shared, flag):
    x = nested(shared, flag)
    x.append(1)


def use_nested_element(rows, flag):
    x = nested_element(rows, flag)
    x.append(1)


def use_element_of_call(rows, flag):
    x = element_of_call(rows, flag)
    x.append(1)


def use_looped(shared, times):
    x = looped(shared, times)
    x.append(1)


def use_fresh_nested(flag):
    x = fresh_nested(flag)
    x.append(1)
"#;

/// A sentinel test whose sentinel side never reaches the value's phi selects no replacement:
/// here the loop's back edge passes `if out is None: raise`, and the loop header also takes the
/// list made before the loop, so `acc` is new on one path and the caller's `out` on another.
const GUARDED_LOOP: &str = r#"def gather(items, out=None):
    acc = []
    for item in items:
        if out is None:
            raise ValueError(item)
        acc = out
    acc.append(1)
    return acc
"#;

#[test]
fn mut112_reports_a_loop_value_a_raising_sentinel_test_guards() {
    let p = Project::new("mut112_guarded_loop");
    p.write("pkg/__init__.py", "")
        .write("pkg/guarded.py", GUARDED_LOOP);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![d("pkg/guarded.py", 7, "gather", "acc")],
        "{diags:#?}"
    );
}

/// What a callee returns, followed back through a `get` default (an element of the parameter, or
/// the new default), a slice (a copy of a list or of an unknown value, a view of a NumPy array),
/// and a display unpacking a parameter (a new dict).
const RETURNED_PARTS: &str = r#"import numpy as np


def rows_of(table, key):
    return table.get(key, [])


def add(table, key, row):
    rows = rows_of(table, key)
    rows.append(row)


def tail(rows):
    return rows[1:]


def use_tail(rows, flag):
    x = tail(rows) if flag else rows
    x.append(1)


def use_tail_only(rows):
    x = tail(rows)
    x.append(1)


def window(arr: np.ndarray):
    return arr[1:]


def use_window(arr: np.ndarray, flag):
    x = window(arr) if flag else []
    x[0] = 1


def use_window_only(arr: np.ndarray, flag):
    x = window(arr) if flag else arr
    x[0] = 1


def merged(base, k):
    return {**base, k: 1}


def use_merged(base, k, flag):
    x = merged(base, k) if flag else base
    x["y"] = 2
"#;

#[test]
fn mut112_follows_returned_defaults_slices_and_unpacking_displays() {
    let p = Project::new("mut112_returned_parts");
    p.write("pkg/__init__.py", "")
        .write("pkg/returns.py", RETURNED_PARTS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let f = "pkg/returns.py";
    assert_eq!(
        found(&diags),
        vec![
            d(f, 10, "add", "rows"),
            d(f, 19, "use_tail", "x"),
            d(f, 33, "use_window", "x"),
            d(f, 47, "use_merged", "x"),
        ],
        "{diags:#?}"
    );
    assert!(message(at(&diags, f, 10)).ends_with("an element of the parameter `table` on another"));
    assert!(message(at(&diags, f, 33)).ends_with("the parameter `arr` on another"));
}

/// Two definitions of one function under a condition, each returning through a phi: what the
/// second returns through a call of a phi's value refers to its own phis, after the first's.
const CONDITIONAL_DEFINITIONS: &str = r#"FAST = True


def identity(x):
    return x


if FAST:
    def pick(rows, flag, other):
        z = [] if flag else [0]
        return z if other else []
else:
    def pick(rows, flag, other):
        y = rows if flag else []
        return identity(y) if other else []


def use_pick(rows, flag, other):
    x = pick(rows, flag, other)
    x.append(1)
"#;

#[test]
fn mut112_follows_the_phis_of_both_conditional_definitions() {
    let p = Project::new("mut112_conditional_definitions");
    p.write("pkg/__init__.py", "")
        .write("pkg/pick.py", CONDITIONAL_DEFINITIONS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let f = "pkg/pick.py";
    assert_eq!(found(&diags), vec![d(f, 20, "use_pick", "x")], "{diags:#?}");
    assert!(message(at(&diags, f, 20)).ends_with("the parameter `rows` on another"));
}

#[test]
fn mut112_follows_returned_calls_through_nested_calls() {
    let p = Project::new("mut112_nested_calls");
    p.write("pkg/__init__.py", "")
        .write("pkg/nested.py", NESTED_CALLEES)
        .write("pkg/callers.py", NESTED_CALLERS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let c = "pkg/callers.py";
    assert_eq!(
        found(&diags),
        vec![
            d(c, 6, "use_nested", "x"),
            d(c, 11, "use_nested_element", "x"),
            d(c, 16, "use_element_of_call", "x"),
            d(c, 21, "use_looped", "x"),
        ],
        "{diags:#?}"
    );
    for (line, borrow) in [
        (6, "the parameter `shared`"),
        (11, "an element of the parameter `rows`"),
        (16, "an element of the parameter `rows`"),
        (21, "the parameter `shared`"),
    ] {
        assert!(
            message(at(&diags, c, line)).ends_with(&format!("{borrow} on another")),
            "{line}: {}",
            message(at(&diags, c, line))
        );
    }
}

/// An attribute of an object the function makes itself is no borrowed state, and a copy that a
/// flag of the caller's picks is the function's choice; an attribute of a parameter, and a copy
/// that another test picks (of the value, or of other state), still count, as does a copy whose
/// edge other branches join first.
const PICKED: &str = r#"class Collector:
    def __init__(self):
        self.errors = []


def collect(tree):
    if not tree:
        return []
    visitor = Collector()
    return visitor.errors


def validate(tree):
    errors = collect(tree)
    errors.append("checked")
    return errors


def local_attribute(flag):
    visitor = Collector()
    alias = visitor
    errors = alias.errors if flag else []
    errors.append(1)
    named = getattr(Collector(), "errors", [])
    named.append(1)
    bare = getattr(Collector(), "errors")
    bare.append(1)


def parameter_attribute(node, flag):
    errors = node.errors if flag else []
    errors.append(1)


def fill(image, mask, value, in_place=False):
    if not in_place:
        image = image.copy()
    image[mask] = value
    return image


def extended(items, copy=True):
    items = list(items) if copy else items
    items.append(1)
    return items


def by_mode(items, mode="copy"):
    chosen = list(items) if mode == "copy" else items
    chosen.append(1)


def either(items, copy, force):
    wanted = copy or force
    if wanted:
        items = list(items)
    items.append(1)


def copied_first(items, flag):
    snapshot = list(items)
    chosen = snapshot if flag else items
    chosen.append(1)


def ordered(items, order=False):
    chosen = sorted(items) if order else items
    chosen.append(1)


def drop_cached(task_ids, cached):
    ids = task_ids if isinstance(task_ids, set) else set(task_ids)
    ids.difference_update(cached)
    return ids


def restricted(caps, config):
    if config.get("bundle2"):
        caps = set(caps)
        caps.add("bundle2")
    if config.get("narrow"):
        caps.add("narrow")
    return caps


def when_given(items):
    if items:
        items = list(items)
    items.append(1)


def joined_first(items, copy, verbose):
    if copy:
        if verbose:
            print("copying")
        items = list(items)
    items.append(1)
"#;

#[test]
fn mut112_leaves_out_attributes_of_new_objects_and_copies_a_flag_picks() {
    let p = Project::new("mut112_picked");
    p.write("pkg/__init__.py", "")
        .write("pkg/picked.py", PICKED);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![
            d("pkg/picked.py", 32, "parameter_attribute", "errors"),
            d("pkg/picked.py", 68, "ordered", "chosen"),
            d("pkg/picked.py", 73, "drop_cached", "ids"),
            d("pkg/picked.py", 82, "restricted", "caps"),
            d("pkg/picked.py", 89, "when_given", "items"),
            d("pkg/picked.py", 97, "joined_first", "items"),
        ]
    );
}

/// A `MUT112` report, a suppression, and the `heki rule` page.
const ONE: &str = "def collect(name, scopes=None):\n    use = scopes or []\n    use.append(name)  # heki: ignore[MUT112]\n    return use\n\n\ndef collect_all(name, scopes=None):\n    use = scopes or []\n    use.append(name)\n    return use\n";

#[test]
fn mut112_selection_suppression_and_rule_page() {
    let p = Project::new("mut112_selection");
    p.write("pkg/__init__.py", "").write("pkg/one.py", ONE);
    assert!(diagnostics(&p, &["--select", "MUT"]).is_empty());
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![d("pkg/one.py", 9, "collect_all", "use")]
    );
    assert_eq!(diags[0]["rule_slug"], "conditional-ownership-mutation");
    assert!(diags[0]["fix"].is_null());
    assert_eq!(
        found(&diagnostics(
            &p,
            &["--select", "conditional-ownership-mutation"]
        ))
        .len(),
        1
    );
    let (code, doc, _) = p.heki(&["rule", "MUT112", "--full"]);
    assert_eq!(code, 0);
    assert!(
        doc.starts_with("# conditional-ownership-mutation (MUT112)\n\n"),
        "{doc}"
    );
    let sections = [
        "\n## What it does\n",
        "\n## Why is this bad?\n",
        "\n## Example\n",
        "\nUse instead:\n",
        "\n## Fix safety\nNo automatic fix.\n",
        "\n## Options\n",
    ];
    let positions: Vec<usize> = sections
        .iter()
        .map(|s| doc.find(s).unwrap_or_else(|| panic!("{s}: {doc}")))
        .collect();
    assert!(positions.is_sorted(), "{doc}");
}

// ================================================================================== LSP

const LSP_CONFIG: &str =
    "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT112\"]\n";
const LSP_PREPARE_COPY: &str =
    "def prepare(config):\n    if config is None:\n        return {}\n    return dict(config)\n";
const LSP_PREPARE_SAME: &str =
    "def prepare(config):\n    if config is None:\n        return {}\n    return config\n";
const LSP_USE: &str = "from pkg.prepare import prepare\n\n\ndef configure(config):\n    cfg = prepare(config)\n    cfg[\"debug\"] = True\n    return cfg\n";
const LSP_BASE: &str =
    "class Box:\n    def __init__(self, items=None):\n        self.items = items or []\n";
const LSP_SUB: &str = "from pkg.base import Box\n\n\nclass Bag(Box):\n    def order(self):\n        return sorted(self.items)\n";
const LSP_SUB_SORTING: &str = "from pkg.base import Box\n\n\nclass Bag(Box):\n    def order(self):\n        self.items.sort()\n";

/// Edit, write, and save `rel` (the way an editor saves a changed document).
fn save(lsp: &mut Lsp, p: &Project, rel: &str, version: i32, text: &str) {
    let u = uri(&p.dir.join(rel));
    lsp.change(&u, version, text);
    p.write(rel, text);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": u}, "text": text}),
    );
}

#[test]
fn mut112_lsp_follows_returns_and_class_families_in_other_files() {
    let p = Project::new("mut112_lsp");
    p.write("pyproject.toml", LSP_CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/prepare.py", LSP_PREPARE_COPY)
        .write("pkg/use.py", LSP_USE)
        .write("pkg/base.py", LSP_BASE)
        .write("pkg/sub.py", LSP_SUB);
    let use_ = uri(&p.dir.join("pkg/use.py"));
    let base = uri(&p.dir.join("pkg/base.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&use_, LSP_USE);
    lsp.open(&base, LSP_BASE);
    lsp.diagnostics(&use_, <[Value]>::is_empty);
    lsp.diagnostics(&base, <[Value]>::is_empty);

    // The callee in another file stops copying its argument: the caller's result is new on one
    // path and the caller's parameter on the other.
    lsp.open(&uri(&p.dir.join("pkg/prepare.py")), LSP_PREPARE_COPY);
    save(&mut lsp, &p, "pkg/prepare.py", 2, LSP_PREPARE_SAME);
    let diags = lsp.diagnostics(&use_, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT112"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 5, "character": 4})
    );
    save(&mut lsp, &p, "pkg/prepare.py", 3, LSP_PREPARE_COPY);
    lsp.diagnostics(&use_, <[Value]>::is_empty);

    // A method of a subclass in another file starts changing the stored attribute in place (its
    // class keeps its methods): the store in the base class is reported.
    lsp.open(&uri(&p.dir.join("pkg/sub.py")), LSP_SUB);
    save(&mut lsp, &p, "pkg/sub.py", 2, LSP_SUB_SORTING);
    let diags = lsp.diagnostics(&base, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["MUT112"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 2, "character": 8})
    );
    save(&mut lsp, &p, "pkg/sub.py", 3, LSP_SUB);
    lsp.diagnostics(&base, <[Value]>::is_empty);
    lsp.stop(true);
}

/// A shallow copy is a new object holding the elements of what it copies: an item of a copy of
/// a parameter is the parameter's item, borrowed, also when a callee returns it.
const COPIED_ELEMENTS: &str = r#"import copy


def first_tags(rows):
    return list(rows)[0]


def tags_of(options, flag):
    tags = dict(options)["tags"] if flag else []
    tags.append("x")


def attr_of(node, flag):
    children = copy.copy(node).children if flag else []
    children.append(1)


def returned(rows, flag):
    tags = first_tags(rows) if flag else []
    tags.append("x")


def deep(options, flag):
    tags = copy.deepcopy(options)["tags"] if flag else []
    tags.append("x")


def the_copy_itself(options, flag):
    merged = dict(options) if flag else {}
    merged["k"] = 1
"#;

#[test]
fn mut112_takes_an_element_of_a_shallow_copy_as_the_copied_values() {
    let p = Project::new("mut112_copied_elements");
    p.write("pkg/__init__.py", "")
        .write("pkg/copies.py", COPIED_ELEMENTS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let f = "pkg/copies.py";
    assert_eq!(
        found(&diags),
        vec![
            d(f, 10, "tags_of", "tags"),
            d(f, 15, "attr_of", "children"),
            d(f, 20, "returned", "tags"),
        ],
        "{diags:#?}"
    );
}

/// An in-place operator on an instance of a project subclass of a builtin container changes it
/// as on the builtin; one on a number binds a new object.
#[test]
fn mut112_an_in_place_operator_changes_a_subclass_of_a_builtin() {
    let p = Project::new("mut112_builtin_subclass");
    p.write(
        "m.py",
        r#"import typing


class Items(list):
    pass


def subclass_cast_back(shared, fresh):
    x = Items() if fresh else typing.cast(Items, shared)
    x += [1]


def int_or_shared(shared, fresh):
    n = 0 if fresh else typing.cast(int, shared)
    n += 1
    return n
"#,
    );
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![d("m.py", 10, "subclass_cast_back", "x")]
    );
}

/// Values stored at constant keys of builtin containers and read back: a key holding a value new
/// on one path and the caller's on another is followed as a variable is, through a display, `get`,
/// a branch, a loop, an unpacking before it, and a `try`. Not followed: another key, a negative
/// one, a key opened between the store and the read (a store with an unknown key or `True`, a
/// deletion, `update`, `|=`, a call the container is handed to, any call or `yield` for a
/// parameter or a container stored elsewhere, in an attribute or a global, a store through
/// another container that may be it, an unpacking after it), a container of unknown class, a key
/// overwritten, and a new object stored in the caller's state (`opts["s"] = {}` where the key is
/// missing), which is that state's on every path.
const CONSTANT_KEYS: &str = r#"def log():
    pass


def prepare(d):
    pass


def local_slot(headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    kwargs["headers"]["X"] = "1"
    return kwargs


def param_slot(opts: dict, headers=None):
    opts["headers"] = headers or {}
    opts["headers"]["X"] = "1"


def display_slot(headers=None):
    kwargs = {"timeout": 1, "headers": headers or {}}
    kwargs["headers"]["X"] = "1"
    return kwargs


def read_by_get(headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    kwargs.get("headers")["X"] = "1"
    return kwargs


def list_item(rows=None):
    table = [None]
    table[0] = rows or []
    table[0].append(1)
    return table


def after_branch(flag, headers=None):
    kwargs = {}
    if flag:
        kwargs["headers"] = headers or {}
    else:
        kwargs["headers"] = {"X": "0"}
    kwargs["headers"]["X"] = "1"
    return kwargs


def unpacked_before(extra, headers=None):
    kwargs = {**extra, "headers": headers or {}}
    kwargs["headers"]["X"] = "1"
    return kwargs


def in_loop(items, headers=None):
    out = []
    for item in items:
        kwargs = {}
        kwargs["headers"] = headers or {}
        kwargs["headers"][item] = "1"
        out.append(kwargs)
    return out


def configure(opts: dict):
    if "stream" not in opts:
        opts["stream"] = {}
    opts["stream"]["usage"] = True


def new_stored():
    kwargs = {}
    kwargs["headers"] = {}
    kwargs["headers"]["X"] = "1"
    return kwargs


def settled(opts: dict):
    opts["s"] = opts.get("s") or {}
    opts["s"]["u"] = 1


def any_key(name, headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    kwargs[name] = "1"
    kwargs["headers"]["X"] = "1"
    return kwargs


def updated_between(extra, headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    kwargs.update(extra)
    kwargs["headers"]["X"] = "1"
    return kwargs


def handed(headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    prepare(kwargs)
    kwargs["headers"]["X"] = "1"
    return kwargs


def param_then_call(opts: dict, headers=None):
    opts["headers"] = headers or {}
    log()
    opts["headers"]["X"] = "1"


def untyped_param(opts, headers=None):
    opts["headers"] = headers or {}
    opts["headers"]["X"] = "1"


class Client:
    def escaped_then_call(self, headers=None):
        kwargs = {}
        self.kwargs = kwargs
        kwargs["headers"] = headers or {}
        log()
        kwargs["headers"]["X"] = "1"

    def through_another(self, headers=None):
        kwargs = {}
        self.kwargs = kwargs
        kwargs["headers"] = headers or {}
        self.kwargs["headers"] = {}
        kwargs["headers"]["X"] = "1"


def other_key(headers=None):
    kwargs = {}
    kwargs["a"] = headers or {}
    kwargs["b"] = {}
    kwargs["b"]["X"] = "1"
    return kwargs


def overwritten(headers=None):
    kwargs = {}
    kwargs["h"] = headers or {}
    kwargs["h"] = {}
    kwargs["h"]["X"] = "1"
    return kwargs


def negative_index(rows=None):
    table = [None]
    table[0] = rows or []
    table[-1].append(1)
    return table[0]


def unpacked_after(extra, headers=None):
    kwargs = {"headers": headers or {}, **extra}
    kwargs["headers"]["X"] = "1"
    return kwargs


def aliased(flag, headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    other = kwargs if flag else {}
    other["headers"] = {}
    kwargs["headers"]["X"] = "1"
    return kwargs


def deleted_between(headers=None):
    kwargs = {"timeout": 1}
    kwargs["headers"] = headers or {}
    del kwargs["timeout"]
    kwargs["headers"]["X"] = "1"
    return kwargs


def param_then_unknown_key(opts: dict, cache: dict, name, headers=None):
    opts["headers"] = headers or {}
    del cache[name]
    opts["headers"]["X"] = "1"


def merged_in_place(extra, headers=None):
    kwargs = {}
    kwargs["headers"] = headers or {}
    before = kwargs
    kwargs |= extra
    before["headers"]["X"] = "1"
    return kwargs


def streamed(opts: dict, headers=None):
    opts["headers"] = headers or {}
    yield headers
    opts["headers"]["X"] = "1"


def flag_key(headers=None):
    kwargs = {1: headers or {}}
    kwargs[True] = {}
    kwargs[1]["X"] = "1"
    return kwargs


def in_try(headers=None):
    kwargs = {}
    try:
        kwargs["headers"] = headers or {}
        log()
    except ValueError:
        kwargs["headers"] = {}
    kwargs["headers"]["X"] = "1"
    return kwargs


def remembered(headers=None):
    global LAST
    kwargs = {}
    kwargs["headers"] = headers or {}
    LAST = kwargs
    log()
    kwargs["headers"]["X"] = "1"
    return kwargs
"#;

#[test]
fn mut112_follows_values_stored_at_constant_keys() {
    let p = Project::new("mut112_constant_keys");
    p.write("pkg/__init__.py", "")
        .write("pkg/keys.py", CONSTANT_KEYS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let k = "pkg/keys.py";
    assert_eq!(
        found(&diags),
        vec![
            d(k, 12, "local_slot", "kwargs[\"headers\"]"),
            d(k, 18, "param_slot", "opts[\"headers\"]"),
            d(k, 23, "display_slot", "kwargs[\"headers\"]"),
            d(k, 30, "read_by_get", "kwargs.get(\"headers\")"),
            d(k, 37, "list_item", "table[0]"),
            d(k, 47, "after_branch", "kwargs[\"headers\"]"),
            d(k, 53, "unpacked_before", "kwargs[\"headers\"]"),
            d(k, 62, "in_loop", "kwargs[\"headers\"]"),
            d(k, 217, "in_try", "kwargs[\"headers\"]"),
        ],
        "{diags:#?}"
    );
    assert_eq!(
        message(at(&diags, k, 12)),
        "`local_slot` changes `kwargs[\"headers\"]` in place, which is a new object on one path and the parameter `headers` on another"
    );
}

/// Callees whose returns tests of their parameters choose between a new object and the
/// argument.
const DECIDED_CALLEES: &str = r#"def pick(items, fresh=False):
    if fresh:
        return []
    return items


def choose(items, fresh=False):
    out = [] if fresh else items
    return out


def ensure(data, ensure_copy=None):
    if ensure_copy is None:
        return data
    return list(data)


def fill(value, inplace=False):
    if inplace:
        return value
    return [value]


def pick_mixed(items, fresh=False):
    if fresh:
        return []
    if items:
        return items
    return []


SETTINGS = {}


def reloaded(items, fresh=False):
    fresh = SETTINGS.get("fresh", fresh)
    if fresh:
        return []
    return items


class Objects:
    def __init__(self):
        self.cache = {}

    def reference(self, clone, force_duplicate=False):
        if not force_duplicate and clone in self.cache:
            return self.cache[clone]
        return clone


class Base:
    def get(self, items, fresh=False):
        if fresh:
            return []
        return items


class Copying(Base):
    def get(self, items, fresh=False):
        return items if not fresh else list(items)


class Plain:
    def get(self, items, fresh=False):
        if fresh:
            return []
        return items


class Keeping(Plain):
    def get(self, items, fresh=False):
        if fresh:
            return items
        return []


class Bag(dict):
    pass


REGISTRY = {}


def lookup(key) -> Bag:
    return REGISTRY[key]


def normalized(value):
    if isinstance(value, Bag):
        return Bag(value)
    return value


def deep(items, a=False, b=False, c=False, d=False, e=False):
    if not a:
        return []
    if b:
        if c:
            if d:
                if e:
                    return items
    return list(items)


def many(items, q=False, p0=False, p1=False, p2=False, p3=False, p4=False, p5=False, p6=False, p7=False, p8=False):
    x = []
    if q:
        x = items
    if p0:
        x = []
    if p1:
        x = []
    if p2:
        x = []
    if p3:
        x = []
    if p4:
        x = []
    if p5:
        x = []
    if p6:
        x = []
    if p7:
        x = []
    if p8:
        x = []
    return x


CONFIGS = {}


def load(name):
    return {"name": name}


def config(name, fresh=False):
    if fresh:
        if name == "a":
            return load(name)
        elif name == "b":
            return load(name)
        elif name == "c":
            return load(name)
        elif name == "d":
            return load(name)
    if name not in CONFIGS:
        CONFIGS[name] = load(name)
    return CONFIGS[name]


def config_or_empty(name, fresh=False):
    if fresh:
        if name == "a":
            return load(name)
        elif name == "b":
            return load(name)
        elif name == "c":
            return load(name)
        elif name == "d":
            return load(name)
        else:
            return {}
    return CONFIGS[name]
"#;

/// Calls of [`DECIDED_CALLEES`] in another module: arguments that rule out the borrowed return, and
/// arguments that leave it.
const DECIDED_CALLERS: &str = r#"from pkg.callees import Base, Objects, Plain, choose, config, config_or_empty, deep, ensure, fill, lookup, many, normalized, pick, pick_mixed, reloaded


def keyword(items):
    out = pick(items, fresh=True)
    out.append(1)
    return out


def positional(items):
    out = pick(items, True)
    out.append(1)
    return out


def local_constant(items):
    flag = True
    out = pick(items, flag)
    out.append(1)
    return out


def conditional_expression(items):
    out = choose(items, True)
    out.append(1)
    return out


def not_none(data):
    out = ensure(data, ensure_copy=True)
    out.append(1)
    return out


def omitted_default(value):
    out = fill(value)
    out.append(1)
    return out


def boolean_chain(objects: Objects, key):
    arr = objects.reference([], force_duplicate=True)
    arr.append(key)
    return arr


def through_a_wrapper(items):
    return pick(items, fresh=True)


def wrapped(items):
    out = through_a_wrapper(items)
    out.append(1)
    return out


def every_override(b: Base, items):
    out = b.get(items, fresh=True)
    out.append(1)
    return out


def open_flag(items, flag):
    out = pick(items, flag)
    out.append(1)
    return out


def cached(objects: Objects, key):
    arr = objects.reference([], force_duplicate=False)
    arr.append(key)
    return arr


def both_left(items):
    out = pick_mixed(items, False)
    out.append(1)
    return out


def rebound_in_the_callee(items):
    out = reloaded(items, fresh=True)
    out.append(1)
    return out


def handed_on(items, fresh):
    return pick(items, fresh)


def wrapped_open(items):
    out = handed_on(items, True)
    out.append(1)
    return out


def an_override_borrowing(p: Plain, items):
    out = p.get(items, fresh=True)
    out.append(1)
    return out


def typed_argument(key):
    out = normalized(lookup(key))
    out["x"] = 1
    return out


def past_the_tests(items):
    out = deep(items, a=False)
    out.append(1)
    return out


def past_the_ways(items):
    out = many(items)
    out.append(1)
    return out


def innermost_past_the_tests(items):
    out = deep(items, a=True, b=True, c=True, d=True)
    out.append(1)
    return out


def outer_test_decided():
    opts = config("e")
    opts["debug"] = True
    return opts


def outer_test_decided_past_a_chain():
    opts = config_or_empty("e")
    opts["debug"] = True
    return opts


def only_inner_tests_decided():
    opts = config("e", fresh=True)
    opts["debug"] = True
    return opts
"#;

/// A test of a callee's parameter that the call's argument decides against rules out the return
/// behind it: a constant passed by keyword, by position, or through a local, a conditional
/// expression, `is None`, the literal default of an omitted parameter, an `and` chain, a wrapper
/// returning such a call, every override of a method, and an `isinstance` test of an argument
/// the caller types by a call's annotation. An argument heki cannot tell, one that
/// leaves both kinds of return, a parameter the callee rebinds before testing it, a wrapper
/// handing its own parameter on, and an override borrowing under the test are still reported.
/// A return behind more tests than a summary keeps is ruled out by the outermost ones (`if
/// fresh:` around a chain of comparisons with literals, to its last `elif` or its `else`), and
/// still reported where only the tests past them decide against it. So are returns in more
/// groups by their tests than a summary keeps.
#[test]
fn mut112_drops_a_callee_return_that_the_arguments_rule_out() {
    let p = Project::new("mut112_call_arguments");
    p.write("pkg/__init__.py", "")
        .write("pkg/callees.py", DECIDED_CALLEES)
        .write("pkg/callers.py", DECIDED_CALLERS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let f = "pkg/callers.py";
    assert_eq!(
        found(&diags),
        vec![
            d(f, 65, "open_flag", "out"),
            d(f, 71, "cached", "arr"),
            d(f, 77, "both_left", "out"),
            d(f, 83, "rebound_in_the_callee", "out"),
            d(f, 93, "wrapped_open", "out"),
            d(f, 99, "an_override_borrowing", "out"),
            d(f, 117, "past_the_ways", "out"),
            d(f, 123, "innermost_past_the_tests", "out"),
            d(f, 141, "only_inner_tests_decided", "opts"),
        ],
        "{diags:#?}"
    );
}

/// Callees whose returned phi, or a phi it may be, is stored in a global, and one that stores
/// nothing.
const STORED_CALLEES: &str = r#"LAST = None


def register(items, fresh):
    global LAST
    out = [] if fresh else items
    LAST = out
    return out


def kept_inside(items, fresh, other):
    global LAST
    x = [] if fresh else items
    LAST = x
    return x if other else []


def pick(items, fresh):
    return [] if fresh else items
"#;

/// Calls of [`STORED_CALLEES`] whose arguments decide the callees' tests.
const STORED_CALLERS: &str = r#"from pkg.callees import kept_inside, pick, register

shared = []


def stored(flag):
    out = register([], False) if flag else shared
    out.append(1)
    return out


def stored_inside(flag):
    out = kept_inside([], False, True) if flag else shared
    out.append(1)
    return out


def unstored_way(flag):
    out = kept_inside([], False, False) if flag else shared
    out.append(1)
    return out


def not_stored(flag):
    out = pick([], False) if flag else shared
    out.append(1)
    return out


def stored_beside_new(flag):
    out = register([], False) if flag else []
    out.append(1)
    return out
"#;

/// A phi the callee stores in a global is held state whichever value it is: the arguments that
/// decide the callee's tests do not make it the argument they pass, so a call returning it is
/// borrowed beside other borrowed state, and borrowed beside a new object. A way the store does
/// not reach, and a callee that stores nothing, still return what the arguments decide.
#[test]
fn mut112_keeps_a_stored_phi_whole_under_the_arguments() {
    let p = Project::new("mut112_stored_phi");
    p.write("pkg/__init__.py", "")
        .write("pkg/callees.py", STORED_CALLEES)
        .write("pkg/callers.py", STORED_CALLERS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let f = "pkg/callers.py";
    assert_eq!(
        found(&diags),
        vec![
            d(f, 20, "unstored_way", "out"),
            d(f, 26, "not_stored", "out"),
            d(f, 32, "stored_beside_new", "out"),
        ],
        "{diags:#?}"
    );
}

/// A base method is summarized once for every receiver, so `self.async_create_flow(data=data)`
/// there reaches each subclass's override. A change of `data` that only another subclass's
/// override makes does not reach a call through `super()` whose receiver cannot be that
/// subclass, at the call or through a helper of the class. The receiver's own override, and a
/// receiver of the base class, still change it.
const FLOWS: &str = r#"class FlowManager:
    async def async_init(self, handler, *, data=None):
        return await self.async_create_flow(handler, data=data)

    async def async_create_flow(self, handler, *, data=None):
        return handler


class MfaFlowManager(FlowManager):
    async def async_create_flow(self, handler, *, data=None):
        data.pop("code", None)
        return handler


class RepairsFlowManager(FlowManager):
    async def async_init(self, handler, *, data=None):
        data = data or {}
        return await super().async_init(handler, data=data)

    async def submit(self, handler, data=None):
        data = data or {}
        return await self.relay(handler, data)

    async def relay(self, handler, data):
        return await super().async_init(handler, data=data)


class ChangingFlowManager(FlowManager):
    async def async_create_flow(self, handler, *, data=None):
        data["seen"] = True
        return handler

    async def async_init(self, handler, *, data=None):
        data = data or {}
        return await super().async_init(handler, data=data)

    async def submit(self, handler, data=None):
        data = data or {}
        return await self.relay(handler, data)

    async def relay(self, handler, data):
        return await super().async_init(handler, data=data)


async def any_manager(manager: FlowManager, data=None):
    data = data or {}
    return await manager.async_init(None, data=data)

"#;

#[test]
fn mut112_a_change_only_another_subclass_makes_is_not_made_through_an_unrelated_receiver() {
    let p = Project::new("mut112_subclass_overrides");
    p.write("pkg/__init__.py", "").write("pkg/flows.py", FLOWS);
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    let path = "pkg/flows.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 35, "ChangingFlowManager.async_init", "data"),
            d(path, 39, "ChangingFlowManager.submit", "data"),
            d(path, 47, "any_manager", "data"),
        ]
    );
}

/// A base method that hands two parameters to calls on `self` is summarized once for every
/// receiver. `First` changes only the first parameter, `Second` only the second, and the base
/// method changes the first one itself through a plain helper, so the first parameter is changed
/// whatever the receiver is and the second only by a `Second`.
const RUNNERS: &str = r#"class Runner:
    def run(self, a, b):
        self.hook_a(a)
        self.hook_b(b)
        self.touch(a)

    def hook_a(self, a):
        pass

    def hook_b(self, b):
        pass

    def touch(self, a):
        a.append(1)


class First(Runner):
    def hook_a(self, a):
        a.append(2)


class Second(Runner):
    def hook_b(self, b):
        b["seen"] = True


def with_base(runner: Runner, a=None, b=None):
    a = a or []
    b = b or {}
    return runner.run(a, b)


def with_first(runner: First, a=None, b=None):
    a = a or []
    b = b or {}
    return runner.run(a, b)


def with_second(runner: Second, a=None, b=None):
    a = a or []
    b = b or {}
    return runner.run(a, b)
"#;

#[test]
fn mut112_a_change_made_whatever_the_receiver_is_leaves_the_other_changes_conditional() {
    let p = Project::new("mut112_two_parameter_overrides");
    p.write("pkg/__init__.py", "")
        .write("pkg/runners.py", RUNNERS);
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    let path = "pkg/runners.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 30, "with_base", "a"),
            d(path, 30, "with_base", "b"),
            d(path, 36, "with_first", "a"),
            d(path, 42, "with_second", "a"),
            d(path, 42, "with_second", "b"),
        ]
    );
}

/// A callee that copies a `Mapping` or a `list` and returns anything else as it is.
const REWRITE: &str = r#"from collections.abc import Mapping
from typing import Any


def rewrite(value: Any) -> Any:
    if isinstance(value, Mapping):
        return {key: rewrite(item) for key, item in value.items()}
    if isinstance(value, list):
        return [rewrite(item) for item in value]
    return value


def copy_of(schema: dict[str, Any]) -> dict[str, Any]:
    return dict(schema)
"#;

/// The callers in another module: the annotation of the parameter a caller passes as itself
/// decides the callee's `isinstance` tests (a `dict`, `Mapping`, or `list` comes back new), as
/// the annotated class of an attribute does; `None`, a `Sequence`, or no annotation leaves the
/// path that returns the argument. A parameter the function changes itself on every path before
/// a change leaves nothing for the conditional copy to keep from the caller.
const SCHEMAS: &str = r#"from collections.abc import Mapping, Sequence
from typing import Any, Optional

from pkg.rewrite import copy_of, rewrite


def renamed(schema: dict[str, Any]) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out


def renamed_mapping(schema: Mapping[str, Any]) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out


def renamed_list(items: list[Any]) -> Any:
    out = rewrite(items)
    out.append("x")
    return out


def renamed_any(schema: Any) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out


def renamed_optional(schema: Optional[dict[str, Any]]) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out


def renamed_sequence(items: Sequence[Any]) -> Any:
    out = rewrite(items)
    out.append("x")
    return out


class Holder:
    data: dict[str, Any]

    def __init__(self) -> None:
        self.data = {}

    def renamed(self) -> Any:
        out = rewrite(self.data)
        out["title"] = "x"
        return out


def annotate(schema: dict[str, Any], nillable: bool) -> dict[str, Any]:
    schema["description"] = "d"
    if nillable:
        schema = copy_of(schema)
        schema["type"] = ["object", "null"]
    schema["abstract"] = True
    return schema


def annotate_borrowed(schema: dict[str, Any], nillable: bool) -> dict[str, Any]:
    if nillable:
        schema = copy_of(schema)
    schema["abstract"] = True
    return schema


def on_one_path(schema: dict[str, Any], flag: bool, nillable: bool) -> dict[str, Any]:
    if flag:
        schema["description"] = "d"
    if nillable:
        schema = copy_of(schema)
    schema["abstract"] = True
    return schema


def in_try(schema: dict[str, Any], nillable: bool) -> dict[str, Any]:
    try:
        del schema["description"]
        print("deleted")
    except KeyError:
        pass
    if nillable:
        schema = copy_of(schema)
    schema["abstract"] = True
    return schema


def two_params(a: dict[str, Any], b: dict[str, Any], c: bool, d: bool) -> dict[str, Any]:
    a["x"] = 1
    x = a if c else b
    if d:
        x = copy_of(x)
    x["y"] = 2
    return x


def after_the_copy(schema: dict[str, Any], nillable: bool) -> dict[str, Any]:
    out = copy_of(schema) if nillable else schema
    schema["description"] = "d"
    out["abstract"] = True
    return out


def before_its_own_change(schema: dict[str, Any], nillable: bool) -> dict[str, Any]:
    out = copy_of(schema) if nillable else schema
    out["abstract"] = True
    schema["description"] = "d"
    return out
"#;

#[test]
fn mut112_leaves_a_callee_undecided_for_an_annotation_naming_several_classes() {
    let p = Project::new("mut112_union_annotation");
    p.write("pkg/__init__.py", "")
        .write("pkg/rewrite.py", REWRITE)
        .write(
            "pkg/schemas.py",
            r#"from typing import Any

from pkg.rewrite import rewrite


def renamed(schema: dict[str, Any]) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out


def renamed_union(schema: dict[str, Any] | list[Any]) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out
"#,
        );
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    // Handed a `dict`, `rewrite` returns a new object. An annotation naming two classes types
    // the parameter by neither, so the isinstance tests of `rewrite` stay undecided and it may
    // return the parameter itself.
    assert_eq!(
        found(&diags),
        vec![d("pkg/schemas.py", 14, "renamed_union", "out")]
    );
}

/// A call of a builtin class types its result: a `slice(...)` argument decides the callee's
/// `isinstance(index, slice)` test, so the callee returns the new list, never the held element.
/// An argument of unknown class (a parameter) leaves both paths.
#[test]
fn mut112_decides_an_isinstance_test_by_the_builtin_class_a_call_constructs() {
    let p = Project::new("mut112_builtin_constructor_argument");
    p.write("pkg/__init__.py", "").write(
        "pkg/sorted_list.py",
        r#"class SortedList:
    def __init__(self):
        self._lists = [[1, 2], [3, 4]]

    def get(self, index):
        if isinstance(index, slice):
            return [1, 2]
        return self._lists[index]

    def by_slice(self, stop):
        out = self.get(slice(0, stop))
        out.reverse()
        return out

    def by_unknown(self, index):
        out = self.get(index)
        out.reverse()
        return out
"#,
    );
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![d("pkg/sorted_list.py", 17, "SortedList.by_unknown", "out")]
    );
}

#[test]
fn mut112_reads_the_callers_annotation_and_its_own_changes_of_the_parameter() {
    let p = Project::new("mut112_borrowed_views");
    p.write("pkg/__init__.py", "")
        .write("pkg/rewrite.py", REWRITE)
        .write("pkg/schemas.py", SCHEMAS);
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    let path = "pkg/schemas.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 27, "renamed_any", "out"),
            d(path, 33, "renamed_optional", "out"),
            d(path, 39, "renamed_sequence", "out"),
            d(path, 67, "annotate_borrowed", "schema"),
            // The earlier change is on one path only.
            d(path, 76, "on_one_path", "schema"),
            // The deletion may raise before it changes, and the handler goes on.
            d(path, 88, "in_try", "schema"),
            // `b` is not changed.
            d(path, 97, "two_params", "x"),
            // The parameter's own change comes after.
            d(path, 110, "before_its_own_change", "out"),
        ]
    );
    assert_eq!(
        message(at(&diags, path, 27)),
        "`renamed_any` changes `out` in place, which is a new object on one path and the parameter `schema` on another"
    );
}

/// `raise X from Y` where X is a new exception on one path and the caught one on another
/// (`wrap` in another module returns its argument for an `SDKError`).
const WRAP: &str = r#"class SDKError(Exception):
    pass


class Retry(SDKError):
    pass


def as_sdk_error(error: Exception) -> SDKError:
    if isinstance(error, SDKError):
        return error
    failure = SDKError("callback failed")
    failure.__cause__ = error
    return failure


def convert(error: Exception) -> SDKError:
    return SDKError(f"failed: {error}")


def kept_primary(primary: BaseException, failure: BaseException) -> BaseException:
    if isinstance(primary, Exception) and not isinstance(failure, Exception):
        if failure.__cause__ is None:
            failure.__cause__ = primary
        return failure
    return primary
"#;

const CAUSES: &str = r#"from pkg.wrap import Retry, SDKError, as_sdk_error, convert, kept_primary


class Call:
    def classify(self, error: BaseException) -> BaseException:
        if isinstance(error, OSError):
            return SDKError("transport")
        return error

    def run(self, step):
        try:
            return step()
        except Exception as error:
            raise self.classify(error) from None


def callback_reported(callback):
    try:
        return callback()
    except Exception as error:
        raise as_sdk_error(error) from None


def callback_other_cause(callback):
    try:
        return callback()
    except Exception as error:
        wrapped = as_sdk_error(error)
        raise wrapped from RuntimeError("callback")


def callback_direct(callback):
    try:
        return callback()
    except SDKError as error:
        raise error from None


def cleanup_reported(primary: Exception, close):
    try:
        close()
    except BaseException as failure:
        replaced = kept_primary(primary, failure)
        raise replaced from None


def callback_kept(callback):
    try:
        return callback()
    except Exception as error:
        if (failure := as_sdk_error(error)) is error:
            raise
        raise failure from None


def callback_kept_cause(callback):
    try:
        return callback()
    except Exception as error:
        failure = as_sdk_error(error)
        raise failure from failure.__cause__


def callback_split(callback):
    try:
        return callback()
    except SDKError:
        raise
    except Exception as error:
        raise as_sdk_error(error) from None


def callback_split_subclass(callback):
    try:
        return callback()
    except (KeyError, Retry):
        raise
    except Exception as error:
        raise as_sdk_error(error) from None


def callback_new(callback):
    try:
        return callback()
    except Exception as error:
        raise convert(error) from None


def callback_plain():
    try:
        int("x")
    except ValueError:
        raise SDKError("bad number") from None


def callback_kept_either_side(callback):
    try:
        return callback()
    except Exception as error:
        failure = as_sdk_error(error)
        if error is failure:
            raise
        if callback is not None:
            raise failure from None
        raise ValueError("no callback")
"#;

#[test]
fn mut112_a_raise_from_replacing_the_cause_of_a_caught_exception() {
    let p = Project::new("mut112_raise_from_caught");
    p.write("pkg/__init__.py", "")
        .write("pkg/wrap.py", WRAP)
        .write("pkg/causes.py", CAUSES);
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    let path = "pkg/causes.py";
    // `Retry` subclasses `SDKError`: an earlier `except Retry` leaves `SDKError`s through.
    assert_eq!(
        found(&diags),
        vec![
            d(path, 14, "Call.run", "self.classify(error)"),
            d(path, 21, "callback_reported", "as_sdk_error(error)"),
            d(path, 29, "callback_other_cause", "wrapped"),
            d(path, 79, "callback_split_subclass", "as_sdk_error(error)"),
        ]
    );
    let run = at(&diags, path, 14);
    assert_eq!(
        message(run),
        "`Call.run` raises `self.classify(error)` from `None`, which is a new object on one path and the caught exception `error` on another: there the raise replaces the cause of `error` and hides its context"
    );
    assert!(run["help"].as_str().unwrap().contains("bare `raise`"));
    assert!(message(at(&diags, path, 29)).contains("from `RuntimeError(\"callback\")`"));
    // Not selected: no report.
    let (_, stdout, _) = p.check(&["--output-format", "json"]);
    assert!(!stdout.contains("MUT112"), "{stdout}");
}

/// A nullable type alias (`MaybeDict = dict[str, Any] | None`) and `Optional` imported under
/// another name allow `None` as `Optional[...]` does: `rewrite` may return the argument itself.
#[test]
fn mut112_reads_nullable_aliases_in_the_callers_annotation() {
    let p = Project::new("mut112_nullable_alias_annotation");
    p.write("pkg/__init__.py", "")
        .write("pkg/rewrite.py", REWRITE)
        .write(
            "pkg/schemas.py",
            r#"from typing import Any, Optional as Maybe

from pkg.rewrite import rewrite

MaybeDict = dict[str, Any] | None


def renamed_alias(schema: MaybeDict) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out


def renamed_maybe(schema: Maybe[dict[str, Any]]) -> Any:
    out = rewrite(schema)
    out["title"] = "x"
    return out
"#,
        );
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![
            d("pkg/schemas.py", 10, "renamed_alias", "out"),
            d("pkg/schemas.py", 16, "renamed_maybe", "out"),
        ]
    );
}

/// A subscript of an instance whose class has a project `__getitem__` is what the method
/// returns, as the call `rows.__getitem__("a")` and the getter `itemgetter("a")(rows)` are: a
/// subclass builds a new list where the base hands out its memo, so each of the three is a new
/// object on one path and what `Rows.__getitem__` returns on another. A `__getitem__` handing out
/// an item it keeps is borrowed on every path, through the subscript and the getter, and so is
/// the item of a `dict`.
#[test]
fn mut112_reads_a_subscript_as_its_getitem_call() {
    let p = Project::new("mut112_subscript_getitem");
    p.write("pkg/__init__.py", "").write(
        "pkg/rows.py",
        r#"from functools import cache
from operator import itemgetter


class Rows:
    @cache
    def __getitem__(self, key):
        return [key]


class EmptyRows(Rows):
    def __getitem__(self, key):
        return []


class Kept:
    def __init__(self) -> None:
        self.items = {"a": [1]}

    def __getitem__(self, key):
        return self.items[key]


def add(rows: Rows):
    rows["a"].append(1)


def add_by_getter(rows: Rows):
    itemgetter("a")(rows).append(1)


def add_by_call(rows: Rows):
    rows.__getitem__("a").append(1)


def add_kept(kept: Kept):
    kept["a"].append(1)


def add_kept_by_getter(kept: Kept):
    itemgetter("a")(kept).append(1)


def add_item(table: dict[str, list[int]]):
    table["a"].append(1)
"#,
    );
    let diags = diagnostics(&p, &["--extend-select", "MUT112"]);
    let path = "pkg/rows.py";
    assert_eq!(
        found(&diags),
        vec![
            d(path, 25, "add", "a value"),
            d(path, 29, "add_by_getter", "a value"),
            d(path, 33, "add_by_call", "a value"),
        ]
    );
    assert_eq!(
        message(at(&diags, path, 25)),
        "`add` changes a value in place, which is a new object on one path and what `Rows.__getitem__` returns on another"
    );
}

/// A value stored after a return is held only on the paths that run the store first.
const RETURN_BEFORE_THE_STORE: &str = r#"STORE = {}


def early(name):
    converted = {"title": name}
    if name == "root":
        return converted
    STORE[name] = converted
    return {"$ref": name}


def use_early(name):
    schema = early(name)
    schema["x"] = 1


def late(name):
    converted = {"title": name}
    STORE[name] = converted
    if name == "root":
        return converted
    return {"$ref": name}


def use_late(name):
    schema = late(name)
    schema["x"] = 1


def looped(names):
    converted = {}
    for n in names:
        if n == "root":
            return converted
        STORE[n] = converted
    return {}


def use_looped(names):
    schema = looped(names)
    schema["x"] = 1
"#;

#[test]
fn mut112_counts_a_store_only_for_the_returns_it_can_precede() {
    let p = Project::new("mut112_return_before_store");
    p.write("pkg/__init__.py", "")
        .write("pkg/store.py", RETURN_BEFORE_THE_STORE);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let s = "pkg/store.py";
    assert_eq!(
        found(&diags),
        vec![
            d(s, 27, "use_late", "schema"),
            d(s, 41, "use_looped", "schema"),
        ],
        "{diags:#?}"
    );
}

/// Past the size of the function's origin walks, a store counts for every return of the value,
/// as it did before stores were ordered against returns: 300 returns before the store keep the
/// report that three returns before it lose.
#[test]
fn mut112_counts_a_store_for_every_return_past_the_walk_budget() {
    let early = |returns: usize| {
        let guards: String = (0..returns)
            .map(|i| format!("    if flags[{i}]:\n        return converted\n"))
            .collect();
        format!(
            "STORE = {{}}\n\n\ndef early(name, flags):\n    converted = {{\"title\": name}}\n{guards}    \
             STORE[name] = converted\n    return {{\"$ref\": name}}\n\n\ndef use_early(name, flags):\n    \
             schema = early(name, flags)\n    schema[\"x\"] = 1\n"
        )
    };
    let p = Project::new("mut112_return_before_store_budget");
    p.write("pkg/__init__.py", "")
        .write("pkg/small.py", &early(3))
        .write("pkg/large.py", &early(300));
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![d("pkg/large.py", 612, "use_early", "schema")],
        "{diags:#?}"
    );
}

/// A cache a module keeps in an item of a global: what the callee returns is that item, or a new
/// object where it does not fill the cache (and a callee storing its parameter's item in a dict it
/// makes stays new, as before). A caller that removes the item (`pop`, `del`) after
/// the call and before the change, on every path, changes an object nothing else holds. A removal
/// before the call, of another key, on one branch, after the change, or of another module's
/// global leaves the report, and so does a callee that may also return state kept elsewhere (an
/// item of its `*args`, an attribute, a global it rebinds) or what another call returns. So does a
/// removal from a global the function rebinds first, one whose result the function keeps, a `pop`
/// a `dict` subclass replaces, in its body or after it, and a result the caller stores elsewhere
/// before the removal. A function moving the item to another key (`pop`, then a store) or
/// rebinding the global to a copy of its own dict leaves the other removals of the item free.
const REMOVED_FROM_THE_CACHE: &str = r#"from typing import cast

_context = {}


def _list_hosts(path):
    try:
        return _context["hosts"]
    except KeyError:
        ret = {}
        try:
            with open(path) as handle:
                for line in handle:
                    ip, *names = line.split()
                    ret.setdefault(ip, []).extend(names)
        except OSError:
            return ret
        _context["hosts"] = ret
        return ret


def _rows(path):
    cached = _context.get("rows")
    if cached is not None:
        return cached
    rows = []
    try:
        with open(path) as handle:
            rows.extend(handle)
    except OSError:
        return rows
    _context["rows"] = rows
    return rows


def add_host(path, ip, alias):
    hosts = _list_hosts(path)
    # the next read goes back to the file
    _context.pop("hosts", None)
    hosts.setdefault(ip, []).append(alias)
    return hosts


def add_host_del(path, ip, alias):
    hosts = _list_hosts(path)
    del _context["hosts"]
    for known in hosts.values():
        if alias in known:
            return hosts
    hosts.setdefault(ip, []).append(alias)
    return hosts


def add_row(path, row):
    rows = _rows(path)
    _context.pop("rows")
    rows.append(row)


def _aliased(path):
    try:
        return _context["rows"]
    except KeyError:
        pass
    made = []
    if not path:
        return made
    kept = cast(list, made)
    _context["rows"] = kept
    return kept


def add_aliased(path, row):
    rows = _aliased(path)
    del _context["rows"]
    rows.append(row)


def _remember(rows):
    if not rows:
        return []
    found = rows.get("x")
    seen = {}
    seen["x"] = found
    return found


def use_remember(rows):
    got = _remember(rows)
    got.append(1)


class Table:
    def __init__(self, path):
        hosts = _list_hosts(path)
        _context.pop("hosts", None)
        self.hosts = hosts

    def add(self, ip):
        self.hosts.setdefault(ip, [])


def popped_first(path, ip, alias):
    _context.pop("hosts", None)
    hosts = _list_hosts(path)
    hosts.setdefault(ip, []).append(alias)


def other_key(path, ip, alias):
    hosts = _list_hosts(path)
    _context.pop("rows", None)
    hosts.setdefault(ip, []).append(alias)


def one_branch(path, ip, alias, fresh):
    hosts = _list_hosts(path)
    if fresh:
        _context.pop("hosts", None)
    hosts.setdefault(ip, []).append(alias)


def popped_after(path, ip, alias):
    hosts = _list_hosts(path)
    hosts.setdefault(ip, []).append(alias)
    _context.pop("hosts", None)


_state = object()
_last = None


def _mixed(path, *extra):
    try:
        return _context["hosts"]
    except KeyError:
        pass
    if extra:
        return extra[0]
    if path is None:
        return getattr(_state, "hosts", {})
    global _last
    made = {}
    _last = made
    return made


def add_mixed(path, ip):
    hosts = _mixed(path)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


def _wrapped(path):
    return _list_hosts(path)


def add_wrapped(path, ip):
    hosts = _wrapped(path)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


def rotate(path, ip):
    global _context
    hosts = _list_hosts(path)
    old = _context
    _context = old.copy()
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])
    return old


def archive(path, ip):
    hosts = _list_hosts(path)
    _context["previous"] = _context.pop("hosts", None)
    hosts.setdefault(ip, [])


class Guarded(dict):
    locked = True

    def pop(self, key, default=None):
        if self.locked:
            return default
        return super().pop(key, default)


_pending = Guarded(hosts={})


def _pending_hosts():
    return _pending.get("hosts", {})


def flush(ip):
    hosts = _pending_hosts()
    _pending.pop("hosts", None)
    hosts.setdefault(ip, [])


class Bound(dict):
    pass


Bound.pop = Guarded.pop
_bound = Bound(hosts={})


def _bound_hosts():
    return _bound.get("hosts", {})


def flush_bound(ip):
    hosts = _bound_hosts()
    _bound.pop("hosts", None)
    hosts.setdefault(ip, [])


def rollover(path, ip):
    hosts = _list_hosts(path)
    _context["previous"] = hosts
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])
"#;

/// A module whose functions fill the item with an object another global holds (`_load`, also
/// through `setdefault`, and `_filled` before reading it back), or with a new object they store
/// in another global as well: every removal of the item leaves the object held.
const REMOVED_FILLED: &str = r#"_context = {}
_defaults = {"hosts": {}}


def _load(fresh):
    if fresh:
        return {}
    hosts = _defaults["hosts"]
    _context["hosts"] = hosts
    return hosts


def build(fresh, ip):
    hosts = _load(fresh)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


def _lookup(fresh):
    if fresh:
        return {}
    return _context.setdefault("hosts", _defaults["hosts"])


def render(fresh, ip):
    hosts = _lookup(fresh)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


def _filled(fresh):
    if fresh:
        return {}
    if "hosts" not in _context:
        _context["hosts"] = _defaults["hosts"]
    return _context["hosts"]


def refill(fresh, ip):
    hosts = _filled(fresh)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


_archive = {}


def _kept_twice(fresh):
    if fresh:
        return {}
    if "hosts" not in _context:
        hosts = {}
        kept = hosts
        _context["hosts"] = kept
        _archive["hosts"] = hosts
    return _context["hosts"]


def refill_kept(fresh, ip):
    hosts = _kept_twice(fresh)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


_all = []


def _batched(fresh):
    if fresh:
        return {}
    batch = {}
    _all.append(batch)
    return _context.setdefault("hosts", batch)


def add_batched(fresh, ip):
    hosts = _batched(fresh)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])


def _defaulted(fresh):
    if fresh:
        return {}
    _context.setdefault("hosts", _defaults["hosts"])
    return _context["hosts"]


def add_defaulted(fresh, ip):
    hosts = _defaulted(fresh)
    _context.pop("hosts", None)
    hosts.setdefault(ip, [])
"#;

const REMOVED_ELSEWHERE: &str = r#"from pkg.hosts import _list_hosts

_context = {}


def add_host_elsewhere(path, ip, alias):
    hosts = _list_hosts(path)
    _context.pop("hosts", None)
    hosts.setdefault(ip, []).append(alias)
"#;

#[test]
fn mut112_leaves_a_cached_object_the_caller_removes_from_the_cache_before_the_change() {
    let p = Project::new("mut112_removed_from_the_cache");
    p.write("pkg/__init__.py", "")
        .write("pkg/hosts.py", REMOVED_FROM_THE_CACHE)
        .write("pkg/filled.py", REMOVED_FILLED)
        .write("pkg/elsewhere.py", REMOVED_ELSEWHERE);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let (s, f, o) = ("pkg/hosts.py", "pkg/filled.py", "pkg/elsewhere.py");
    assert_eq!(
        found(&diags),
        vec![
            d(o, 9, "add_host_elsewhere", "hosts"),
            d(f, 16, "build", "hosts"),
            d(f, 28, "render", "hosts"),
            d(f, 42, "refill", "hosts"),
            d(f, 62, "refill_kept", "hosts"),
            d(f, 79, "add_batched", "hosts"),
            d(f, 92, "add_defaulted", "hosts"),
            d(s, 106, "popped_first", "hosts"),
            d(s, 112, "other_key", "hosts"),
            d(s, 119, "one_branch", "hosts"),
            d(s, 124, "popped_after", "hosts"),
            d(s, 150, "add_mixed", "hosts"),
            d(s, 160, "add_wrapped", "hosts"),
            d(s, 169, "rotate", "hosts"),
            d(s, 176, "archive", "hosts"),
            d(s, 198, "flush", "hosts"),
            d(s, 216, "flush_bound", "hosts"),
            d(s, 223, "rollover", "hosts"),
        ],
        "{diags:#?}"
    );
}

/// What may keep the cached object elsewhere leaves it held after the removal: a project helper
/// between the call and the removal (here one rebinding the global and keeping the old dict, so
/// the removal runs on the new one), also on one branch, and a store of the result through a
/// conditional expression or a copy before the removal, also on another path or in an earlier
/// turn of a loop (the cache still holds the object, and the next call returns it). So does a
/// callee filling the cache under a key it does not spell with objects its caller hands it, or
/// with a new object it also stores under the item's key. The helper after the removal, the
/// store after it, and a callee filling the cache with new objects under such a key alone
/// leave the object free.
const HELD_AFTER_THE_REMOVAL: &str = r#"_state = {"rows": []}
_history = []


def _rows(fresh):
    if fresh:
        return []
    return _state.get("rows", [])


def _reset():
    global _state
    _history.append(_state)
    _state = {}


def _reload():
    _reset()


def update(fresh):
    items = _rows(fresh)
    _reload()
    _state.pop("rows", None)
    items.append(1)


def update_if(fresh, again):
    items = _rows(fresh)
    if again:
        _reload()
    _state.pop("rows", None)
    items.append(1)


def update_then_reload(fresh):
    items = _rows(fresh)
    _state.pop("rows", None)
    _reload()
    items.append(1)


_cache = {}


def _load(overrides):
    if not overrides:
        return []
    for key, value in overrides.items():
        _cache[key] = value
    return _cache["rows"]


def process(overrides):
    items = _load(overrides)
    _cache.pop("rows", None)
    items.append(2)


_built = {}


def _build(keys):
    if not keys:
        return []
    for key in keys:
        _built[key] = []
    return _built["rows"]


def process_built(keys):
    items = _build(keys)
    _built.pop("rows", None)
    items.append(2)


_pending = {}
_previous = {}


def _pending_rows():
    return _pending.get("rows", [])


def flush(archive):
    items = _pending_rows()
    _previous["rows"] = items if archive else []
    _pending.pop("rows", None)
    items.append(3)


def flush_kept(archive):
    items = _pending_rows()
    kept = items
    if archive:
        _previous["rows"] = kept
    _pending.pop("rows", None)
    items.append(3)


def flush_after(archive):
    items = _pending_rows()
    _pending.pop("rows", None)
    _previous["rows"] = items if archive else []
    items.append(3)


def retry(flags):
    for skip in flags:
        items = _pending_rows()
        if skip:
            _previous["last"] = items
            continue
        _pending.pop("rows", None)
        items.append(4)


def alternate(skip):
    items = _pending_rows()
    if skip:
        _previous["last"] = items
        return
    _pending.pop("rows", None)
    items.append(5)


_marked = {}


def _marked_rows(key, fresh):
    if fresh:
        return []
    rows = []
    _marked["rows"] = rows
    _marked[key] = rows
    return _marked["rows"]


def mark(key, fresh):
    items = _marked_rows(key, fresh)
    _marked.pop("rows", None)
    items.append(6)
"#;

#[test]
fn mut112_keeps_a_cached_object_held_by_what_runs_between_the_call_and_the_removal() {
    let p = Project::new("mut112_held_after_the_removal");
    p.write("pkg/__init__.py", "")
        .write("pkg/held.py", HELD_AFTER_THE_REMOVAL);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let s = "pkg/held.py";
    assert_eq!(
        found(&diags),
        vec![
            d(s, 25, "update", "items"),
            d(s, 33, "update_if", "items"),
            d(s, 57, "process", "items"),
            d(s, 89, "flush", "items"),
            d(s, 98, "flush_kept", "items"),
            d(s, 115, "retry", "items"),
            d(s, 124, "alternate", "items"),
            d(s, 142, "mark", "items"),
        ],
        "{diags:#?}"
    );
}

/// Removals of a cache item where another function of the module may have left the object held
/// elsewhere as well: one storing its caller's object in the item (`put`), filling the cache with
/// `update` or `|=` from a mapping it is handed or through a project helper, storing one new list
/// under several keys in a loop, copying the cache (`dict(G)`, `other.update(G)`), keeping what
/// it reads from the item, or a global made as a copy of another dict or a display holding
/// another global's list. So does a caller storing the result through a cast before the
/// removal. A copy the function makes before storing it, a `clear`, the dict itself or a deep
/// copy kept elsewhere, and a cast stored after the removal leave the object free.
const HELD_ELSEWHERE_IN_THE_MODULE: &str = r#"from copy import deepcopy
from typing import cast

_given = {}


def put(rows):
    _given["rows"] = rows


def _given_rows(fresh):
    if fresh:
        return []
    return _given.get("rows", [])


def update_given(fresh):
    items = _given_rows(fresh)
    _given.pop("rows", None)
    items.append(1)


_copied = {}


def put_copy(rows):
    _copied["rows"] = list(rows)


def _copied_rows(fresh):
    if fresh:
        return []
    return _copied.get("rows", [])


def update_copied(fresh):
    items = _copied_rows(fresh)
    _copied.pop("rows", None)
    items.append(1)


_merged = {}


def _merged_rows(overrides):
    if not overrides:
        return []
    _merged.update(overrides)
    return _merged["rows"]


def process_merged(overrides):
    items = _merged_rows(overrides)
    _merged.pop("rows", None)
    items.append(2)


_joined = {}


def _joined_rows(overrides):
    global _joined
    if not overrides:
        return []
    _joined |= overrides
    return _joined["rows"]


def process_joined(overrides):
    items = _joined_rows(overrides)
    _joined.pop("rows", None)
    items.append(2)


_cleared = {}


def _cleared_rows(fresh):
    if fresh:
        _cleared.clear()
        return []
    return _cleared.setdefault("rows", [])


def process_cleared(fresh):
    items = _cleared_rows(fresh)
    _cleared.pop("rows", None)
    items.append(2)


_casts = {"rows": []}
_saved = {}


def _cast_rows():
    return _casts.get("rows", [])


def archive_cast():
    items = _cast_rows()
    _saved["last"] = cast(list, items)
    _casts.pop("rows", None)
    items.append(1)


def archive_cast_after():
    items = _cast_rows()
    _casts.pop("rows", None)
    _saved["last"] = cast(list, items)
    items.append(1)


_keyed = {}


def _keyed_rows(keys):
    if not keys:
        return []
    rows = []
    for key in keys:
        _keyed[key] = rows
    return _keyed["rows"]


def update_keyed(keys):
    items = _keyed_rows(keys)
    _keyed.pop("rows", None)
    items.append(1)


_snapped = {"rows": []}
_history = []


def _snapped_rows(fresh):
    if fresh:
        return []
    return _snapped.get("rows", [])


def snapshot():
    _history.append(dict(_snapped))


def update_snapped(fresh):
    snapshot()
    items = _snapped_rows(fresh)
    _snapped.pop("rows", None)
    items.append(1)


_mirrored = {"rows": []}
_mirror = {}


def _mirrored_rows(fresh):
    if fresh:
        return []
    return _mirrored.get("rows", [])


def mirror():
    _mirror.update(_mirrored)


def update_mirrored(fresh):
    mirror()
    items = _mirrored_rows(fresh)
    _mirrored.pop("rows", None)
    items.append(1)


_listed = {"rows": []}


def _listed_rows(fresh):
    if fresh:
        return []
    return _listed.get("rows", [])


def remember():
    _history.append(_listed)
    _history.append(deepcopy(_listed))


def update_listed(fresh):
    remember()
    items = _listed_rows(fresh)
    _listed.pop("rows", None)
    items.append(1)


_read = {}
_last = {}


def _read_rows(fresh):
    if fresh:
        return []
    return _read.setdefault("rows", [])


def remember_read():
    _last["rows"] = _read["rows"]


def update_read(fresh):
    items = _read_rows(fresh)
    _read.pop("rows", None)
    items.append(1)


DEFAULTS = {"rows": []}
_settings = dict(DEFAULTS)


def _settings_rows(fresh):
    if fresh:
        return []
    return _settings.get("rows", [])


def update_settings(fresh):
    items = _settings_rows(fresh)
    _settings.pop("rows", None)
    items.append(1)


SHARED_ROWS = []
_seeded = {"rows": SHARED_ROWS}


def _seeded_rows(fresh):
    if fresh:
        return []
    return _seeded.get("rows", [])


def update_seeded(fresh):
    items = _seeded_rows(fresh)
    _seeded.pop("rows", None)
    items.append(1)


_helped = {}


def _fill(cache, rows):
    cache["rows"] = rows


def _helped_rows(rows):
    if rows is None:
        return []
    _fill(_helped, rows)
    return _helped["rows"]


def update_helped(rows):
    items = _helped_rows(rows)
    _helped.pop("rows", None)
    items.append(1)
"#;

#[test]
fn mut112_keeps_a_cached_object_another_function_of_the_module_may_hold() {
    let p = Project::new("mut112_held_elsewhere_in_the_module");
    p.write("pkg/__init__.py", "")
        .write("pkg/shared.py", HELD_ELSEWHERE_IN_THE_MODULE);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let s = "pkg/shared.py";
    assert_eq!(
        found(&diags),
        vec![
            d(s, 20, "update_given", "items"),
            d(s, 55, "process_merged", "items"),
            d(s, 72, "process_joined", "items"),
            d(s, 103, "archive_cast", "items"),
            d(s, 128, "update_keyed", "items"),
            d(s, 149, "update_snapped", "items"),
            d(s, 170, "update_mirrored", "items"),
            d(s, 211, "update_read", "items"),
            d(s, 227, "update_settings", "items"),
            d(s, 243, "update_seeded", "items"),
            d(s, 263, "update_helped", "items"),
        ],
        "{diags:#?}"
    );
}

/// A public cache another module fills, by an item store through an import of the global or by
/// `update` through the module: a removal of the item leaves the object that module's caller
/// holds held. A module that only tests, reads, and removes the item leaves it free.
const FILLED_ELSEWHERE: &str = r#"CACHE = {}
MERGED = {}
READ = {}


def rows(fresh):
    if fresh:
        return []
    return CACHE.get("rows", [])


def update(fresh):
    items = rows(fresh)
    CACHE.pop("rows", None)
    items.append(1)


def merged_rows(fresh):
    if fresh:
        return []
    return MERGED.get("rows", [])


def update_merged(fresh):
    items = merged_rows(fresh)
    MERGED.pop("rows", None)
    items.append(1)


def read_rows(fresh):
    if fresh:
        return []
    if "rows" not in READ:
        READ["rows"] = []
    return READ["rows"]


def update_read(fresh):
    items = read_rows(fresh)
    READ.pop("rows", None)
    items.append(1)
"#;

const FILLED_ELSEWHERE_FILL: &str = r#"from pkg import cache
from pkg.accessor import lent
from pkg.cache import CACHE, READ


def put(rows):
    CACHE["rows"] = rows


def merge(more):
    cache.MERGED.update(more)


def lend(rows):
    lent()["rows"] = rows


def peek():
    if "rows" in READ:
        return len(READ["rows"])
    return 0


def drop():
    READ.pop("rows", None)
"#;

/// A function handing the cache dict back to its callers (`cache()`, also after binding the global
/// to a new dict), which fill it here or in another module: every item may hold an object a
/// caller holds. A function returning only the size of another cache, or the dict a global held
/// before the function bound it to a new one, leaves that cache's removals free.
const FILLED_THROUGH_AN_ACCESSOR: &str = r#"_cache = {}
_lent = {}
_kept = {}


def cache():
    return _cache


def put(rows):
    cache()["rows"] = rows


def rows(fresh):
    if fresh:
        return []
    return _cache.get("rows", [])


def update(fresh):
    items = rows(fresh)
    _cache.pop("rows", None)
    items.append(1)


def lent():
    return _lent


def lent_rows(fresh):
    if fresh:
        return []
    return _lent.get("rows", [])


def update_lent(fresh):
    items = lent_rows(fresh)
    _lent.pop("rows", None)
    items.append(1)


def kept_count():
    return len(_kept)


def kept_rows(fresh):
    if fresh:
        return []
    if "rows" not in _kept:
        _kept["rows"] = []
    return _kept["rows"]


def update_kept(fresh):
    items = kept_rows(fresh)
    _kept.pop("rows", None)
    items.append(1)


_fresh = {}


def fresh_cache(clear):
    global _fresh
    if clear:
        _fresh = {}
    return _fresh


def fill_fresh(rows):
    fresh_cache(False)["rows"] = rows


def fresh_rows(fresh):
    if fresh:
        return []
    return _fresh.get("rows", [])


def update_fresh(fresh):
    items = fresh_rows(fresh)
    _fresh.pop("rows", None)
    items.append(1)


_swapped = {}


def swap():
    global _swapped
    old = _swapped
    _swapped = {}
    return old


def swapped_rows(fresh):
    if fresh:
        return []
    if "rows" not in _swapped:
        _swapped["rows"] = []
    return _swapped["rows"]


def update_swapped(fresh):
    items = swapped_rows(fresh)
    _swapped.pop("rows", None)
    items.append(1)
"#;

#[test]
fn mut112_keeps_a_cached_object_another_module_or_an_accessors_caller_may_fill() {
    let p = Project::new("mut112_filled_elsewhere");
    p.write("pkg/__init__.py", "")
        .write("pkg/cache.py", FILLED_ELSEWHERE)
        .write("pkg/fill.py", FILLED_ELSEWHERE_FILL)
        .write("pkg/accessor.py", FILLED_THROUGH_AN_ACCESSOR);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let (c, a) = ("pkg/cache.py", "pkg/accessor.py");
    assert_eq!(
        found(&diags),
        vec![
            d(a, 23, "update", "items"),
            d(a, 39, "update_lent", "items"),
            d(a, 83, "update_fresh", "items"),
            d(c, 15, "update", "items"),
            d(c, 27, "update_merged", "items"),
        ],
        "{diags:#?}"
    );
}

/// A callee returning an attribute of its parameter on one path and a new object on another: the
/// attribute is part of the caller's argument, so a caller passing an object it made changes its
/// own object on both paths. A parameter, an attribute, a global, or the caller's `self` or `cls`
/// passed in still borrows, and an attribute of a method's own receiver, of a parameter whose
/// default is an object (shared by every call leaving it out), or of a parameter the callee also
/// stores in an object it did not make stays held.
const PARAMETER_ATTRIBUTES: &str = r#"class Array:
    def __init__(self, data):
        self.data = data

    def __setitem__(self, key, value):
        self.data[key] = value


class Wrapper:
    def __init__(self, data):
        self.data = data


def unwrap(x, raw):
    if raw:
        return x.data
    return Array(x)


def unwrap_named(x, raw):
    if raw:
        return getattr(x, "data", None)
    return Array(x)


WRAPPER = Wrapper([1, 2, 3])


def fresh(raw: bool):
    array = unwrap(Wrapper([1, 2, 3]), raw)
    array[0] = 5
    return array


def fresh_named(raw: bool):
    array = unwrap_named(Wrapper([1, 2, 3]), raw)
    array[0] = 5
    return array


def handed(wrapper, raw: bool):
    array = unwrap(wrapper, raw)
    array[0] = 5
    return array


def handed_named(wrapper, raw: bool):
    array = unwrap_named(wrapper, raw)
    array[0] = 5
    return array


def global_one(raw: bool):
    array = unwrap(WRAPPER, raw)
    array[0] = 5
    return array


class Holder:
    def __init__(self):
        self.wrapper = Wrapper([1, 2, 3])
        self.data = [1, 2, 3]

    def attribute(self, raw: bool):
        array = unwrap(self.wrapper, raw)
        array[0] = 5
        return array

    def itself(self, raw: bool):
        array = unwrap(self, raw)
        array[0] = 5
        return array

    def own_data(self, raw: bool):
        if raw:
            return self.data
        return []


def receiver_fresh(raw: bool):
    items = Holder().own_data(raw)
    items.append(1)
    return items


class Config:
    def __init__(self):
        self.settings = {}


DEFAULT = Config()


def settings_of(config=DEFAULT):
    if config is None:
        return {}
    return config.settings


def defaulted(flag):
    settings = settings_of() if flag else {}
    settings["x"] = 1
    return settings


def headers_of(obj):
    if obj is None:
        return {}
    return obj.headers


class Child(Holder):
    headers = {}

    @classmethod
    def from_class(cls, flag):
        headers = headers_of(cls) if flag else {}
        headers["x"] = 1
        return headers


SAVED = []


def unwrap_kept(x, raw):
    SAVED.append(x)
    if raw:
        return x.data
    return Array(x)


def fresh_kept(raw: bool):
    array = unwrap_kept(Wrapper([1, 2, 3]), raw)
    array[0] = 5
    return array


def unwrap_graph(x, raw):
    graph = {"source": x}
    if raw:
        return x.data
    return Array(graph)


def fresh_graph(raw: bool):
    array = unwrap_graph(Wrapper([1, 2, 3]), raw)
    array[0] = 5
    return array
"#;

/// The same callee imported on two paths, from a module that resolves it to either.
const TWO_PATH_INIT: &str = r#"import os

from pkg.core import from_array

if os.environ.get("PKG_EXPR"):
    from pkg.expr import from_array
"#;

const TWO_PATH_CORE: &str = r#"class Array:
    def __init__(self, data):
        self.data = data

    def __setitem__(self, key, value):
        self.data[key] = value


class Wrapper:
    def __init__(self, data):
        self.data = data


def from_array(x):
    if isinstance(x, Wrapper):
        return x.data
    return Array(x)
"#;

const TWO_PATH_EXPR: &str = r#"from pkg.core import Array


def from_array(x):
    return Array(x)
"#;

const TWO_PATH_USE: &str = r#"import pkg


def fill():
    values = [1, 2, 3]
    array = pkg.from_array(values.copy())
    array[0] = 5
    return array


def fill_given(values):
    array = pkg.from_array(values)
    array[0] = 5
    return array
"#;

#[test]
fn mut112_takes_an_attribute_of_a_parameter_as_part_of_the_argument() {
    let p = Project::new("mut112_parameter_attributes");
    p.write("pkg/__init__.py", TWO_PATH_INIT)
        .write("pkg/core.py", TWO_PATH_CORE)
        .write("pkg/expr.py", TWO_PATH_EXPR)
        .write("pkg/attributes.py", PARAMETER_ATTRIBUTES)
        .write("use.py", TWO_PATH_USE);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    let s = "pkg/attributes.py";
    assert_eq!(
        found(&diags),
        vec![
            d(s, 43, "handed", "array"),
            d(s, 49, "handed_named", "array"),
            d(s, 55, "global_one", "array"),
            d(s, 66, "Holder.attribute", "array"),
            d(s, 71, "Holder.itself", "array"),
            d(s, 82, "receiver_fresh", "items"),
            d(s, 102, "defaulted", "settings"),
            d(s, 118, "Child.from_class", "headers"),
            d(s, 134, "fresh_kept", "array"),
            d("use.py", 13, "fill_given", "array"),
        ],
        "{diags:#?}"
    );
    assert!(
        message(at(&diags, s, 43)).ends_with("an element of the parameter `wrapper` on another"),
        "{diags:#?}"
    );
}

/// A callee returning an attribute of its parameter on one path: an argument the caller did not
/// build (`cls`, `type(self)`, `super()`, a library result, or a parameter left to `**kwargs`)
/// still borrows; one it built (a literal, a copy, a constructor call) is its own.
const BORROWED_ARGUMENTS: &str = r#"import logging


class Box:
    def __init__(self, data):
        self.data = data


def pick(obj, reuse):
    if reuse:
        return obj.data
    return []


def pick_keyword(reuse, *, obj):
    return obj.data if reuse else []


class Store:
    data = []

    @classmethod
    def add(cls, reuse):
        rows = pick(cls, reuse)
        rows.append(1)

    def record(self, reuse):
        rows = pick(type(self), reuse)
        rows.append(1)


class Sub(Store):
    def save(self, reuse):
        rows = pick(super(), reuse)
        rows.append(1)


def library(reuse):
    rows = pick(logging.getLogger(), reuse)
    rows.append(1)


def forward(reuse, **kwargs):
    rows = pick_keyword(reuse, **kwargs)
    rows.append(1)


def built(reuse):
    first = pick(Box([]), reuse)
    first.append(1)
    values = [1, 2, 3]
    second = pick(values.copy(), reuse)
    second.append(1)
    third = pick_keyword(reuse, obj=Box([]))
    third.append(1)
"#;

#[test]
fn mut112_borrows_a_part_of_an_argument_the_caller_did_not_build() {
    let p = Project::new("mut112_borrowed_arguments");
    p.write("borrowed.py", BORROWED_ARGUMENTS);
    let diags = diagnostics(&p, &["--select", "MUT112"]);
    assert_eq!(
        found(&diags),
        vec![
            d("borrowed.py", 25, "Store.add", "rows"),
            d("borrowed.py", 29, "Store.record", "rows"),
            d("borrowed.py", 35, "Sub.save", "rows"),
            d("borrowed.py", 40, "library", "rows"),
            d("borrowed.py", 45, "forward", "rows"),
        ],
        "{diags:#?}"
    );
}
