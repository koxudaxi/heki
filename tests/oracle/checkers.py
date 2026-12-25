"""Checks each exact claim against the runs `monitor.py` recorded.

One function per claim kind takes the claim (from `plan.py`), the runs of the program, and the
project's sources, and returns how many instances of the claim the runs exercised and the
refutations among them. A refutation names the premise it contradicts. It is a bug in heki unless
the program broke an assumption of `docs/precision.md`; such a case is returned as a violation
instead, with the assumption.

The claims, as the rule pages state them:

- `EFF101`: whenever the reported call returns, a waiting call has run during it, one the report
  names (a call that raised still ran).
- `EFF105`: whenever the reported call returns, a call that touched the file system has run
  during it, one the report names.
- `EFF103`: every iteration of the loop that completes sends a database statement, one the report
  names.
- `EFF102`: every iteration of the loop that completes makes a new client, one the report names.
- `EFF109`: whenever the reported call runs, the function holds a lock, and the call attempts
  to take that lock again without returning first (the fakes record the blocking attempt on a
  lock the run holds, then end it); a call that returned normally without such an attempt
  refutes the claim.
- `EFF116`: whenever the reported call returns, it ran no function body (it only created a
  generator), and no generator of the reported function starts later in the run (the programs
  make the function's generators at the reported call only).
- `DATA101`: on every iteration that completes, the variable's new value was built by the
  reallocating calls from its value at the start of the iteration.
- `MUT101`: whenever the reported write runs on an instance that holds a value of the cached
  property, that value was computed by a run of the property's getter that loaded the written
  attribute of the instance (itself or in the calls it made on it), the write rebinds the
  attribute with a plain store or changes its object in place, and the value is still in the
  instance when the writing method returns normally.
- `MUT106`: the loop of the second pass gets no item, or, where the previous iteration of a loop
  around it made the first pass, none after its first run in each entry of that loop.
- `MUT110`: whenever the named line runs during the reported call, reached through the calls the
  report shows, it changes the caller's object in place.
- `MUT111`: the object whose cached property the function reads gets the property from its
  getter, and its class is one that runs the writer.
- `MUT114`: the reported line changes in place a list, dict, or set that the cached function
  returned.
- `MUT118`: whenever the deep copy receives an instance of the class that holds an `object()`
  sentinel in the attribute, the copy holds another object there.
- `MUT119`: the object the change runs on is held by nothing when the statement ends, the change
  is the changing method of its builtin type or an item assignment or deletion of it, and a
  target the change's result is assigned to holds `None`.
- `OPT101` ... `OPT130` (the proven tier): the accumulator is of the builtin type the rule names
  when the statement runs; the rewrite keeps the program's behaviour (`compare_outcomes`).
- `OPT113` (the exact tier): an inner item whose key differs runs only the loads of the two keys
  and the comparison, no key load runs project code, and the inner loop steps through the same
  items with the same keys on every outer iteration.
- `IMP102`: importing each module the report names first, in a fresh interpreter, raises the
  `ImportError` of a partially initialized module at the reported statement.
- `IMP104`, `IMP302`: importing the claim's module from the wheel the project builds raises
  `ModuleNotFoundError` for the development module at the reported import.
"""

from __future__ import annotations

import ast

from plan import normalize_api

# The index of a kept-value line's facts in its `line` event (monitor.py), after `attrs_after`.
KEPT_FACTS = 17

CATALOG_KINDS = ("sleep", "net", "subprocess", "db_stmt", "db_other", "thread")
CONTAINER_KINDS = ("list", "dict", "set")
BUILTIN_CONTAINERS = ("list", "dict", "set", "bytearray", "deque")


class Result:
    def __init__(self, claim):
        self.claim = claim
        self.checked = 0
        self.refutations = []
        self.violations = []

    def refute(self, kind, premise, run, detail, assumption=None):
        finding = {
            "rule": self.claim["rule"],
            "claim": self.claim["id"],
            "kind": kind,
            "premise": premise,
            "entry": run.get("entry"),
            "input": run.get("input"),
            "detail": detail,
        }
        if assumption is not None:
            finding["assumption"] = assumption
            target = self.violations
        else:
            target = self.refutations
        for known in target:
            if known["kind"] == kind:
                known["count"] = known.get("count", 1) + 1
                return
        target.append(finding)

    def as_dict(self):
        return {
            "claim": self.claim["id"],
            "rule": self.claim["rule"],
            "checked": self.checked,
            "refutations": self.refutations,
            "violations": self.violations,
        }


def valid_runs(runs):
    for run in runs:
        if run.get("status") in ("ok", "exc") and not run.get("monitor_errors"):
            yield run


def _of(events, tag, key=None):
    return [e for e in events if e[0] == tag and (key is None or e[1] == key)]


def _inside(fakes, start, end):
    return [f for f in fakes if start < f[1] < end]


def _brief(fake):
    stack = fake[6]
    where = f"{stack[0][0]}:{stack[0][2]}" if stack else "?"
    return {"api": fake[2], "kind": fake[3], "waits": fake[4], "arg": fake[5], "at": where}


# ---------------------------------------------------------------------------------------------
# EFF101
# ---------------------------------------------------------------------------------------------
def check_eff101(claim, runs, sources=None):
    result = Result(claim)
    named = set(claim.get("witnesses") or ())
    for run in valid_runs(runs):
        events = run["events"]
        fakes = _of(events, "fake")
        for call in _of(events, "call", claim["site"]):
            if call[5] != "ok":
                continue
            result.checked += 1
            inside = _inside(fakes, call[3], call[4])
            waits = [f for f in inside if f[4]]
            if waits:
                if named and not any(normalize_api(f[2]) in named for f in waits):
                    result.refute(
                        "witness",
                        "Waits: the waiting call that ran is not the one named",
                        run,
                        {"named": sorted(named), "ran": [_brief(f) for f in waits]},
                    )
                continue
            catalog = [f for f in inside if f[3] in CATALOG_KINDS]
            detail = {"ran": [_brief(f) for f in inside], "named": sorted(named)}
            if not catalog:
                result.refute(
                    "no-wait",
                    "Every return / Every implementation: the call returned without reaching a catalog call",
                    run,
                    detail,
                )
                continue
            if sources is not None and all(
                f[3] in ("sleep", "net") and r6_excused(f, sources) for f in catalog
            ):
                result.refute("no-wait", "Waits", run, detail, assumption="R6")
                continue
            result.refute(
                "no-wait",
                "Waits: the catalog call ran but did not wait for input or output",
                run,
                detail,
            )
    return result


def r6_excused(fake, sources):
    """Whether a call that returned at once got its deciding argument from an expression heki
    cannot evaluate (assumption R6): not a literal, a module constant, or a parameter."""
    stack = fake[6]
    if not stack:
        return False
    path, _qualname, line, col = stack[0][:4]
    source = sources.get(path)
    if source is None:
        return False
    tree = source.tree
    call = None
    for node in ast.walk(tree):
        if isinstance(node, ast.Call) and node.lineno == line and (col is None or node.col_offset == col):
            call = node
            break
    if call is None or not call.args:
        return False
    return not _evaluable(call.args[0], tree, line)


def _evaluable(expr, tree, line):
    """A literal, a name the module binds to a literal, or a parameter of the enclosing function:
    values heki is to evaluate (rule pages of `EFF101`; `docs/precision.md`, R6). A name imported
    from another module, or any other expression, is not."""
    if isinstance(expr, ast.Constant):
        return True
    if isinstance(expr, ast.Tuple):
        return all(_evaluable(e, tree, line) for e in expr.elts)
    if not isinstance(expr, ast.Name):
        return False
    for stmt in tree.body:
        if isinstance(stmt, ast.Assign) and any(
            isinstance(t, ast.Name) and t.id == expr.id for t in stmt.targets
        ):
            return isinstance(stmt.value, ast.Constant)
    for node in ast.walk(tree):
        if (
            isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
            and node.lineno <= line <= node.end_lineno
        ):
            params = node.args.posonlyargs + node.args.args + node.args.kwonlyargs
            if any(p.arg == expr.id for p in params):
                return True
    return False


# ---------------------------------------------------------------------------------------------
# EFF105
# ---------------------------------------------------------------------------------------------
def check_eff105(claim, runs, sources=None):
    result = Result(claim)
    named = set(claim.get("witnesses") or ())
    for run in valid_runs(runs):
        events = run["events"]
        fakes = _of(events, "fake")
        for call in _of(events, "call", claim["site"]):
            if call[5] != "ok":
                continue
            result.checked += 1
            inside = [f for f in _inside(fakes, call[3], call[4]) if f[3] == "fs"]
            touched = [f for f in inside if f[4]]
            if touched:
                if named and not any(normalize_api(f[2]) in named for f in touched):
                    result.refute(
                        "witness",
                        "Touches the file system: the file system call that ran is not the one named",
                        run,
                        {"named": sorted(named), "ran": [_brief(f) for f in touched]},
                    )
                continue
            detail = {"ran": [_brief(f) for f in inside], "named": sorted(named)}
            premise = (
                "Touches the file system: the catalog call ran without the file system"
                if inside
                else "Every return / Every implementation: the call returned without a file system call"
            )
            result.refute("no-file-system", premise, run, detail)
    return result


# ---------------------------------------------------------------------------------------------
# EFF103 and EFF102
# ---------------------------------------------------------------------------------------------
def check_eff103(claim, runs, sources=None):
    return _every_iteration_has(
        claim,
        runs,
        kind="db_stmt",
        refutation="no-statement",
        premise="Sends",
        what=("the statement sent", "a statement", "before sending"),
    )


def check_eff102(claim, runs, sources=None):
    return _every_iteration_has(
        claim,
        runs,
        kind="client",
        refutation="no-client",
        premise="Allocates",
        what=("the client made", "a new client", "before making a client"),
    )


def _every_iteration_has(claim, runs, kind, refutation, premise, what):
    """Every iteration of the claim's loop that completes runs a fake of `kind`, one the report
    names; `what` words the refutations (the event, its absence, a raise before it)."""
    event, absent, raised = what
    result = Result(claim)
    named = set(claim.get("witnesses") or ())
    for run in valid_runs(runs):
        events = run["events"]
        fakes = _of(events, "fake")
        calls = _of(events, "call", claim["site"])
        for it in _of(events, "iter", claim["loop"]):
            if not it[6]:
                continue
            result.checked += 1
            start, end = it[4], it[5]
            inside = _inside(fakes, start, end)
            done = [f for f in inside if f[3] == kind]
            if done:
                if named and not any(normalize_api(f[2]) in named for f in done):
                    result.refute(
                        "witness",
                        f"{premise}: {event} is not the one named",
                        run,
                        {"named": sorted(named), "ran": [_brief(f) for f in done]},
                    )
                continue
            ran = [c for c in calls if start < c[3] < end]
            if not ran:
                stated = "Every iteration: the reported call did not run on this iteration"
            elif any(c[5] == "ok" for c in ran):
                stated = f"Every return / Every implementation / {premise}: the call returned without {absent}"
            else:
                stated = f"Every iteration: the reported call raised {raised}, and the iteration went on"
            result.refute(
                refutation,
                stated,
                run,
                {"ran": [_brief(f) for f in inside], "named": sorted(named), "calls": [c[5] for c in ran]},
            )
    return result


# ---------------------------------------------------------------------------------------------
# EFF109
# ---------------------------------------------------------------------------------------------
def _held_before(locks, seq):
    """The identities of the locks the run holds at `seq`, from the lock fakes' events."""
    held = set()
    for event in locks:
        if event[1] >= seq:
            break
        lock, what = event[5]
        if what == "taken":
            held.add(lock)
        elif what == "released":
            held.discard(lock)
    return held


def check_eff109(claim, runs, sources=None):
    result = Result(claim)
    for run in valid_runs(runs):
        events = run["events"]
        locks = [f for f in _of(events, "fake") if f[3] == "lock"]
        for call in _of(events, "call", claim["site"]):
            held = _held_before(locks, call[3])
            inside = _inside(locks, call[3], call[4])
            waited = [f for f in inside if f[5][1] == "self"]
            detail = {"held": len(held), "inside": [f[5][1] for f in inside]}
            if not held:
                result.checked += 1
                result.refute("not-held", "Held: the call ran while the run held no lock", run, detail)
                continue
            if waited:
                result.checked += 1
                if not any(f[5][0] in held for f in waited):
                    result.refute(
                        "other-lock",
                        "Same lock: the call waited for a lock it took itself, not the one held",
                        run,
                        detail,
                    )
                continue
            if call[5] != "ok":
                continue
            result.checked += 1
            if any(f[5] == [lock, "released"] for f in inside for lock in held):
                result.refute("given-back", "Held: the call gave the held lock back", run, detail)
            elif any(f[5][1] == "taken" for f in inside):
                result.refute("other-lock", "Same lock: the call took another lock", run, detail)
            else:
                result.refute(
                    "returned",
                    "Non-reentrant / Every return / Every implementation: the call returned without"
                    " waiting for the held lock",
                    run,
                    detail,
                )
    return result


# ---------------------------------------------------------------------------------------------
# EFF116
# ---------------------------------------------------------------------------------------------
def check_eff116(claim, runs, sources=None):
    result = Result(claim)
    generator = claim["generator"]
    for run in valid_runs(runs):
        events = run["events"]
        starts = _of(events, "start")
        for call in _of(events, "call", claim["site"]):
            if call[5] != "ok":
                continue
            result.checked += 1
            ran = [s[3] for s in starts if call[3] < s[1] < call[4]]
            if ran:
                result.refute(
                    "body-ran",
                    "Generator function / Every implementation: the call ran a function's body",
                    run,
                    {"ran": ran[:5]},
                )
                continue
            later = [s for s in starts if s[1] > call[4] and s[3] == generator]
            if later:
                result.refute(
                    "iterated",
                    "Never iterated: a generator of the function started after the call",
                    run,
                    {"started": generator, "at": [later[0][4], later[0][6]]},
                )
    return result


# ---------------------------------------------------------------------------------------------
# DATA101
# ---------------------------------------------------------------------------------------------
def check_data101(claim, runs, sources=None):
    result = Result(claim)
    target = claim["target"]
    for run in valid_runs(runs):
        events = run["events"]
        fakes = [f for f in _of(events, "fake") if f[3] == "realloc"]
        for it in _of(events, "iter", claim["loop"]):
            if not it[6]:
                continue
            start_caps, end_caps = it[7] or {}, it[9] or {}
            first, last = start_caps.get(target), end_caps.get(target)
            if not first or not last:
                continue
            result.checked += 1
            built = {first[0]}
            reallocs = _inside(fakes, it[4], it[5])
            for f in reallocs:
                if any(i in built for i in f[7]) and f[8] is not None:
                    built.add(f[8])
            if last[0] != first[0] and last[0] in built:
                continue
            if not reallocs:
                premise = "Every iteration: no reallocating call returned on this iteration"
            elif last[0] == first[0]:
                premise = "Loop-carried on every path: the value was not rebuilt on this iteration"
            else:
                premise = "Loop-carried on every path / Reallocates: the new value was not built from the previous one"
            result.refute(
                "not-rebuilt",
                premise,
                run,
                {
                    "before": first[1:],
                    "after": last[1:],
                    "reallocations": [_brief(f) for f in reallocs],
                },
            )
    return result


# ---------------------------------------------------------------------------------------------
# MUT106
# ---------------------------------------------------------------------------------------------
def check_mut106(claim, runs, sources=None):
    result = Result(claim)
    for run in valid_runs(runs):
        ends = _of(run["events"], "exhaust", claim["loop"])
        items = _of(run["events"], "iter", claim["loop"])
        repeats = _of(run["events"], "iter", claim["repeated_by"]) if "repeated_by" in claim else []

        def repeated_in(event):
            """The entry of the loop repeating the pass that `event` is in: each may begin with an
            iterator of its own."""
            return next((r[3] for r in repeats if r[2] == event[2] and r[4] < event[4] <= r[5]), None)

        first_run = {}
        for event in ends + items:
            key = (event[2], repeated_in(event))
            first_run[key] = min(event[3], first_run.get(key, event[3]))

        def second(event):
            return "repeated_by" not in claim or event[3] > first_run[event[2], repeated_in(event)]

        result.checked += len({(e[2], e[3]) for e in ends + items if second(e)})
        got = [e for e in items if second(e)]
        if got:
            result.refute(
                "got-items",
                "Single-pass / Full first pass / On every path / Every iteration / Nothing else taken: "
                "the second pass got items",
                run,
                {"items": len(got)},
            )
    return result


# ---------------------------------------------------------------------------------------------
# MUT110
# ---------------------------------------------------------------------------------------------
def operated(claim, line):
    """The objects a line changed in place: a builtin container method called on them, a
    subscript store or `del` into what a name held, an augmented assignment that left the name
    on the same object, or a change of their contents."""
    before = {i: snap for i, _t, snap in line[7]}
    after = {i: snap for i, _t, snap in line[8]}
    exact = {i for i, t, _snap in line[7] if t in BUILTIN_CONTAINERS}
    objects = {i for i in before if before[i] != after.get(i)}
    objects.update(m[0] for m in line[9])
    names_before = line[11] if len(line) > 11 else {}
    names_after = line[12] if len(line) > 12 else {}
    # A store or an augmented assignment changes a builtin container even when it leaves the
    # same contents (`s |= {x}` with `x` already in `s`); a subclass's override may do nothing.
    for name in claim.get("stores", ()):
        if names_before.get(name) in exact:
            objects.add(names_before[name])
    for name in claim.get("augs", ()):
        if names_before.get(name) in exact and names_after.get(name) == names_before[name]:
            objects.add(names_before[name])
    return objects


def check_mut110(claim, runs, sources=None):
    result = Result(claim)
    param = claim["target"]
    hops = [list(h) for h in claim["hops"]]
    for run in valid_runs(runs):
        events = run["events"]
        lines = _of(events, "line", claim["line_id"])
        for call in _of(events, "call", claim["site"]):
            captured = (call[6] or {}).get(param)
            if not captured:
                continue
            obj = captured[0]
            for line in lines:
                if not call[3] < line[3] <= line[4] <= call[4]:
                    continue
                chain = line[6] or []
                cut = next((k for k, frame in enumerate(chain) if frame[4] == call[2]), None)
                if cut is None:
                    continue
                shown = [[frame[0], frame[2]] for frame in reversed(chain[1 : cut + 1])]
                if shown != hops:
                    continue
                if line[5] != "ok":
                    continue
                result.checked += 1
                changed = operated(claim, line)
                muts = line[9]
                if obj in changed:
                    continue
                others = sorted(changed)
                premise = (
                    "Passed as itself: the line changed another object"
                    if others
                    else "Changed at the line: the line ran and left the caller's object unchanged"
                )
                result.refute(
                    "not-changed",
                    premise,
                    run,
                    {"object": captured[1:], "line": claim["change"], "mutations": muts},
                )
    return result


# ---------------------------------------------------------------------------------------------
# MUT101 and MUT111
# ---------------------------------------------------------------------------------------------
def check_mut101(claim, runs, sources=None):
    result = Result(claim)
    for run in valid_runs(runs):
        events = run["events"]
        # A run of the getter on another instance may return the same object (a small integer,
        # an interned string): only a run on the instance itself computed its kept value.
        rets = [(e[3], e[2], e[4], e[7] if len(e) > 7 else None) for e in _of(events, "ret", claim["ret"])]
        starts = {e[2]: e[1] for e in _of(events, "start")}
        loads = [e for e in _of(events, "load") if e[4] == claim["attr"]]
        kept_at_return = {e[2]: e[5] for e in _of(events, "kept_ret", claim["writer_ret"])}
        for line in _of(events, "line", claim["line_id"]):
            facts = line[KEPT_FACTS] if len(line) > KEPT_FACTS else None
            if line[5] != "ok" or not facts or facts["before"].get("kept") is None:
                continue
            before, after = facts["before"], facts["after"]
            # An instance of a class that defines nothing under the property's name holds no
            # value of the property: the claim says nothing of it.
            if not before.get("has"):
                continue
            result.checked += 1
            kept, obj = before["kept"], before["self"]
            if not before.get("cached"):
                result.refute(
                    "not-cached-property",
                    "Cached property: the instance's class does not get the property from the getter",
                    run,
                    {"class": before.get("class")},
                )
                continue
            computed = [r for r in rets if r[2] == kept and r[3] == obj and r[0] < line[3]]
            if not computed:
                result.refute(
                    "not-getter-value",
                    "Cached property: the value the instance keeps is none the getter returned",
                    run,
                    {"class": before.get("class")},
                )
                continue
            ret_seq, act, _, _ = computed[-1]
            begun = starts.get(act, -1)
            read = any(begun <= e[2] <= ret_seq and e[3] == obj for e in loads)
            if not read:
                result.refute(
                    "not-read",
                    "Reads on every path: the run of the getter that computed the kept value did not load the attribute",
                    run,
                    {"attr": claim["attr"], "class": before.get("class")},
                )
            if claim["rebinds"]:
                if not before.get("plain"):
                    result.refute(
                        "not-plain-store",
                        "Plain write: storing the attribute on the instance's class runs code",
                        run,
                        {"class": before.get("class")},
                    )
            else:
                held = (before.get("attr") or [None])[0]
                changed = held is not None and (
                    held in {m[0] for m in line[9]} or after.get("attr") != before.get("attr")
                )
                if not changed:
                    result.refute(
                        "not-changed",
                        "Plain write: the line ran and changed nothing of the attribute's object",
                        run,
                        {"attr": before.get("attr"), "after": after.get("attr")},
                    )
            if line[2] in kept_at_return and kept_at_return[line[2]] != kept:
                result.refute(
                    "removed",
                    "Kept to the return: the kept value is gone or replaced when the writer returns normally",
                    run,
                    {"class": before.get("class")},
                )
    return result


def check_mut111(claim, runs, sources=None):
    result = Result(claim)
    for run in valid_runs(runs):
        for line in _of(run["events"], "line", claim["line_id"]):
            facts = line[KEPT_FACTS] if len(line) > KEPT_FACTS else None
            if line[5] != "ok" or not facts:
                continue
            result.checked += 1
            before = facts["before"]
            if not before.get("cached"):
                result.refute(
                    "not-cached-property",
                    "Runs the writer: the object read does not get the property from the getter",
                    run,
                    {"class": before.get("class"), "mro": before.get("mro")},
                )
    return result


# ---------------------------------------------------------------------------------------------
# MUT114
# ---------------------------------------------------------------------------------------------
def check_mut114(claim, runs, sources=None):
    result = Result(claim)
    cached = {}
    for run in runs:
        for ret in _of(run.get("events", []), "ret", claim["ret"]):
            cached[ret[4]] = ret[6] if len(ret) > 6 else ret[5]
    for run in valid_runs(runs):
        for line in _of(run["events"], "line", claim["line_id"]):
            if line[5] != "ok":
                continue
            result.checked += 1
            types = {i: t for i, t, _snap in line[7]}
            for m in line[9]:
                types.setdefault(m[0], m[2])
            changed = operated(claim, line)
            after_of = {i: snap for i, _t, snap in line[8]}
            hits = [i for i in changed if i in cached]
            if not hits:
                premise = (
                    "Same object: the line changed an object the cached function did not return"
                    if changed
                    else "Changed in place: the line ran and changed nothing it names"
                )
                result.refute(
                    "not-cached-object",
                    premise,
                    run,
                    {
                        "changed": sorted(types.get(i, "?") for i in changed),
                        "line_objects": [[t, snap, after_of.get(i)] for i, t, snap in line[7]],
                    },
                )
                continue
            if not any(cached[i] in CONTAINER_KINDS for i in hits):
                result.refute(
                    "not-container",
                    "Container kind: the cached object is not a list, dict, or set",
                    run,
                    {"types": [cached[i] for i in hits]},
                )
    return result


# ---------------------------------------------------------------------------------------------
# MUT115: an object below a shallow copy, which the copied value held there
# ---------------------------------------------------------------------------------------------
# The classes whose augmented assignment changes the object in place.
IN_PLACE_TYPES = ("list", "dict", "set", "bytearray", "deque")


def check_mut115(claim, runs, sources=None):
    """At each run of the change line that completes, after the copy line ran in the same
    activation, for the first of the claim's candidates that applies (an augmented assignment
    changes its target in place when the target is a builtin container, else the object it stores
    into): the object the line changes is the one the copied value held at the access path when
    the copy line started (else Still shared), the copy held that object there when the copy line
    ended (else Shallow copy), and the line changed it (else Changed below the copy): a store, a
    delete, and an in-place operator change it by running; a method call must show a builtin
    changing method or a change of its contents. A path that cannot be loaded without running
    code is not checked."""
    result = Result(claim)
    for run in valid_runs(runs):
        copies = {}
        events = sorted(
            (e for e in run["events"] if e[0] == "line" and e[1] in (claim["copy_line_id"], claim["line_id"])),
            key=lambda e: e[3],
        )
        for event in events:
            evals_before = event[13] if len(event) > 13 else {}
            evals_after = event[14] if len(event) > 14 else {}
            if event[1] == claim["copy_line_id"]:
                if event[5] == "ok":
                    copies[event[2]] = (evals_before, evals_after)
                continue
            if event[5] != "ok" or event[2] not in copies:
                continue
            change = _applying_change(claim["changes"], evals_before)
            if change is None:
                continue
            copy_before, copy_after = copies[event[2]]
            held = copy_before.get(change["held"])
            in_copy = copy_after.get(change["copy"])
            changed_before = evals_before.get(change["changed"])
            changed_after = evals_after.get(change["changed"])
            if held is None or changed_before is None:
                continue
            result.checked += 1
            if in_copy is not None and in_copy[0] != held[0]:
                result.refute(
                    "copy-holds-another-object",
                    "Shallow copy: the copy does not hold the object the copied value holds there",
                    run,
                    {"held": held[1], "in_copy": in_copy[1]},
                )
                continue
            if changed_before[0] != held[0]:
                result.refute(
                    "not-the-copied-object",
                    "Still shared: the line changes another object than the copied value held there",
                    run,
                    {"held": held[1:], "changed": changed_before[1:]},
                )
                continue
            if change["kind"] != "call":
                continue
            same_after = changed_after is not None and changed_after[0] == changed_before[0]
            mutated = any(m[0] == changed_before[0] for m in event[9])
            if same_after and changed_after[2] == changed_before[2] and not mutated:
                result.refute(
                    "unchanged",
                    "Changed below the copy: the line ran and left the object as it was",
                    run,
                    {"object": changed_before[1:]},
                )
    return result


def _applying_change(changes, evals_before):
    """The first candidate change that applies at a run of the line: an in-place one only where
    its target holds a builtin container when the line starts."""
    for change in changes:
        if change["kind"] == "inplace":
            target = evals_before.get(change["changed"])
            if target is None or target[1] not in IN_PLACE_TYPES:
                continue
        return change
    return None


# ---------------------------------------------------------------------------------------------
# MUT118
# ---------------------------------------------------------------------------------------------
def check_mut118(claim, runs, sources=None):
    result = Result(claim)
    attr = claim["attr"]
    for run in valid_runs(runs):
        for line in _of(run["events"], "line", claim["line_id"]):
            if line[5] != "ok" or len(line) < 17:
                continue
            original = line[15].get(f"{claim['original']}.{attr}")
            copied = line[16].get(f"{claim['copy']}.{attr}")
            if original is None:
                continue
            _oid, classes, held, held_type = original
            # Only an instance holding a bare `object()` is an instance of the claim.
            if held is None or held_type != "object":
                continue
            qualname = claim["class_qualname"]
            if not any(c.endswith("." + qualname) for c in classes):
                result.refute(
                    "not-an-instance",
                    "Deep-copied: the copied object is not an instance of the class",
                    run,
                    {"classes": classes},
                    assumption="R2",
                )
                continue
            # A line that ended before the copy was bound records no copy: nothing to check.
            if copied is None:
                continue
            result.checked += 1
            if copied[2] is None or copied[2] == held:
                result.refute(
                    "sentinel-kept",
                    "Deep-copied: the copy does not hold a new object in the attribute",
                    run,
                    {"original": original, "copy": copied},
                )
    return result


# ---------------------------------------------------------------------------------------------
# MUT119
# ---------------------------------------------------------------------------------------------
def check_mut119(claim, runs, sources=None):
    result = Result(claim)
    for run in valid_runs(runs):
        for event in _of(run["events"], "lost", claim["line_id"]):
            if event[5] != "ok":
                continue
            facts = event[6]
            if not _changed_by_the_builtin(claim, facts, result, run):
                continue
            if facts["held"] is None and not _made_by_a_builtin(claim, facts["made"]):
                continue
            result.checked += 1
            if facts["held"]:
                result.refute(
                    "still-held",
                    "Unnamed: the statement binds the changed object to a name"
                    if facts["named"]
                    else "New object: the changed object is still held when the statement ends",
                    run,
                    {"held": facts["held"], "holders": facts["holders"], "type": facts["type"], "made": facts["made"]},
                )
                continue
            for expr, held in facts["results"].items():
                if held is not None and not held[0]:
                    result.refute(
                        "result-not-none",
                        f"Changed in place: `{expr}` holds a `{held[1]}`, not the `None` the change returns",
                        run,
                        {"target": expr, "type": held[1]},
                    )
    return result


def _made_by_a_builtin(claim, made):
    """Whether an object the line did not see is new and held by nothing but the change: a
    display, what a builtin maker called at the object's expression returned, or the slice of a
    list or bytearray there (neither the maker nor the change keeps it)."""
    if made is None:
        return claim["base"] == "display"
    return made[0] in ("call", "slice") and made[2]


def _changed_by_the_builtin(claim, facts, result, run):
    """Whether the change ran as its builtin type makes it: the changing method of the receiver's
    builtin type, or an item assignment or deletion that ran no `__setitem__` / `__delitem__` of
    the program. A method call that did not run is no instance of the claim."""
    if claim["form"] == "method":
        if facts["method"] is None:
            return False
        name, builtin, program_method = facts["method"]
        if builtin:
            return True
        what = f"the program's `{program_method}`" if program_method else f"`{name}`, no changing method of it"
        result.checked += 1
        result.refute(
            "not-changed-in-place",
            f"Changed in place: the change ran {what}",
            run,
            {"method": facts["method"], "type": facts.get("type")},
        )
        return False
    if facts["store"] is None:
        return True
    result.checked += 1
    result.refute(
        "not-changed-in-place",
        f"Changed in place: the item {'assignment' if claim['form'] == 'store' else 'deletion'} ran the "
        f"program's `{facts['store']}`",
        run,
        {"store": facts["store"], "type": facts.get("type")},
    )
    return False


# ---------------------------------------------------------------------------------------------
# OPT proven tier: the accumulator's type when the statement runs
# ---------------------------------------------------------------------------------------------
def check_opt_type(claim, runs, sources=None):
    result = Result(claim)
    name = claim.get("type_name")
    expected = set(claim.get("expected_types") or ())
    if not name or not expected:
        return result
    for run in valid_runs(runs):
        for line in _of(run["events"], "line", claim["line_id"]):
            seen = (line[10] or {}).get(name)
            if seen is None:
                continue
            result.checked += 1
            if seen not in expected:
                result.refute(
                    "not-exact-type",
                    "Builtin type by construction: the value is not of the builtin type the rule names",
                    run,
                    {"name": name, "type": seen, "expected": sorted(expected)},
                )
    return result


# ---------------------------------------------------------------------------------------------
# OPT113
# ---------------------------------------------------------------------------------------------
def check_opt113(claim, runs, sources=None):
    result = Result(claim)
    allowed = set(claim["allowed_lines"])
    test_lines = set(claim["test_lines"])
    keys = claim.get("keys") or []
    names = claim.get("inner_names") or []
    for run in valid_runs(runs):
        events = run["events"]
        code = [e for e in events if e[0] in ("start", "resume")]
        iters = _of(events, "iter", claim["inner"])
        exhausted = {(e[2], e[3]) for e in _of(events, "exhaust", claim["inner"])}
        traversals = {}
        for it in iters:
            act, start, end, fetch = it[2], it[4], it[5], it[11]
            body = it[8] or {}
            from_test = [
                c
                for c in code
                if c[0] == "start" and start < c[1] < end and c[5] == act and c[6] in test_lines
            ]
            if from_test:
                result.refute(
                    "key-runs-code",
                    "Equality of keys: loading a key ran code of the project",
                    run,
                    {"ran": sorted({c[3] for c in from_test})},
                )
            item = tuple((body.get(n) or [None])[0] for n in names)
            if names and all(v is not None for v in item):
                inner_key = body.get("key:" + keys[1]) if len(keys) == 2 else None
                traversals.setdefault((act, it[3]), []).append((item, inner_key))
            if len(keys) != 2:
                continue
            outer_value, inner_value = body.get("key:" + keys[0]), body.get("key:" + keys[1])
            if not isinstance(outer_value, list) or not isinstance(inner_value, list):
                continue
            if not (outer_value[1] and inner_value[1]) or outer_value[0] == inner_value[0]:
                continue
            result.checked += 1
            extra = sorted(set(it[10] or ()) - allowed)
            if extra:
                result.refute(
                    "busy-on-mismatch",
                    "Idle on a mismatch: an inner item whose key differs ran other statements",
                    run,
                    {"lines": extra, "keys": [outer_value[0], inner_value[0]]},
                )
            advanced = [c for c in code if fetch < c[1] < end]
            if advanced:
                result.refute(
                    "code-on-mismatch",
                    "Idle on a mismatch: an inner item whose key differs ran code of the project",
                    run,
                    {"ran": sorted({c[3] for c in advanced})},
                )
        _check_same_collection(result, run, traversals, exhausted)
    return result


def _check_same_collection(result, run, traversals, exhausted):
    by_act = {}
    for (act, entry), steps in traversals.items():
        by_act.setdefault(act, []).append((entry, steps))
    for act, entries in by_act.items():
        full = [steps for entry, steps in entries if (act, entry) in exhausted]
        reference = full[0] if full else max((steps for _e, steps in entries), key=len)
        items = [s[0] for s in reference]
        key_of = {s[0]: s[1] for s in reference}
        for entry, steps in entries:
            seen = [s[0] for s in steps]
            complete = (act, entry) in exhausted
            if (complete and seen != items) or (not complete and seen != items[: len(seen)]):
                result.refute(
                    "collection-changed",
                    "Same collection, same keys: the inner loop stepped through other items on a later outer iteration",
                    run,
                    {"first": len(items), "later": len(seen)},
                )
                break
            changed = [s for s in steps if s[0] in key_of and s[1] != key_of[s[0]]]
            if changed:
                result.refute(
                    "key-changed",
                    "Same collection, same keys: an inner item's key changed between outer iterations",
                    run,
                    {"before": key_of[changed[0][0]], "after": changed[0][1]},
                )
                break


# ---------------------------------------------------------------------------------------------
# IMP102, IMP104, IMP201 and IMP302: imports in a fresh interpreter (`import_runs.py`)
# ---------------------------------------------------------------------------------------------
def _import_outcome(run):
    if run.get("error") is None:
        return "completed"
    return f"raised {run['error']} at {run.get('where')}: {run.get('message', '')[:300]}"


def check_imp102(claim, runs, sources=None):
    """Each module the report names, imported first in a fresh interpreter from the roots heki
    derives the names from, raises the `ImportError` of a partially initialized module at the
    reported statement."""
    result = Result(claim)
    at = [claim["path"], claim["line"]]
    for run in runs:
        if run.get("entry") not in claim["entries"]:
            continue
        result.checked += 1
        circular = run.get("error") == "ImportError" and "partially initialized module" in run.get("message", "")
        if circular and run.get("where") == at:
            continue
        kind = "import-completes" if run.get("error") is None else "fails-elsewhere"
        premise = f"Claim: importing `{run['entry']}` first {_import_outcome(run)}"
        result.refute(kind, premise, run, {"claimed": at, "outcome": _import_outcome(run)})
    return result


def check_missing_module(claim, runs, sources=None):
    """The claim's module, imported in a fresh interpreter from the wheel the project builds,
    raises `ModuleNotFoundError` for the module the report says is missing (or a package holding
    it) at the reported import (`claim["at"]`: the file as the wheel installs it)."""
    result = Result(claim)
    target = claim["target"]
    for run in runs:
        if run.get("entry") != claim["module"]:
            continue
        result.checked += 1
        name = run.get("name") or ""
        missing = run.get("error") == "ModuleNotFoundError" and (target == name or target.startswith(name + "."))
        if missing and name and run.get("where") == claim["at"]:
            continue
        kind = "import-completes" if run.get("error") is None else "fails-elsewhere"
        premise = f"Claim: importing `{run['entry']}` from the wheel {_import_outcome(run)}"
        result.refute(kind, premise, run, {"claimed": claim["at"], "outcome": _import_outcome(run)})
    return result


def check_imp302(claim, runs, sources=None):
    """`check_missing_module` for the runs that reach the reported import. One that ends at another
    import before it, without the module, says nothing about the claim."""

    def reached(run):
        return run.get("error") is None or run.get("where") == claim["at"] or claim["target"] in (run.get("loaded") or ())

    return check_missing_module(claim, [run for run in runs if reached(run)])


def check_imp201(claim, runs, sources=None):
    """Importing the reported importer module loads the claimed forbidden module into
    `sys.modules` (or its owning parent module only when the claim is for a name imported from
    that module)."""
    result = Result(claim)
    target = claim["target"]
    is_name = bool(claim.get("is_name"))
    parent = target.rsplit(".", 1)[0] if is_name and "." in target else None
    for run in runs:
        if run.get("entry") != claim["module"]:
            continue
        result.checked += 1
        loaded = set(run.get("loaded") or ())
        ok = run.get("error") is None and (target in loaded or (parent is not None and parent in loaded))
        if ok:
            continue
        kind = "import-failed" if run.get("error") is not None else "module-not-loaded"
        premise = f"Claim: importing `{run['entry']}` did not load `{target}` ({_import_outcome(run)})"
        result.refute(kind, premise, run, {"target": target, "outcome": _import_outcome(run)})
    return result


CHECKERS = {
    "EFF101": check_eff101,
    "EFF105": check_eff105,
    "EFF102": check_eff102,
    "EFF103": check_eff103,
    "EFF109": check_eff109,
    "EFF116": check_eff116,
    "DATA101": check_data101,
    "MUT101": check_mut101,
    "MUT106": check_mut106,
    "MUT110": check_mut110,
    "MUT111": check_mut111,
    "MUT114": check_mut114,
    "MUT115": check_mut115,
    "MUT118": check_mut118,
    "MUT119": check_mut119,
    "OPT101": check_opt_type,
    "OPT102": check_opt_type,
    "OPT103": check_opt_type,
    "OPT110": check_opt_type,
    "OPT111": check_opt_type,
    "OPT120": check_opt_type,
    "OPT121": check_opt_type,
    "OPT130": check_opt_type,
    "OPT113": check_opt113,
    "IMP102": check_imp102,
    "IMP104": check_missing_module,
    "IMP302": check_imp302,
    "IMP201": check_imp201,
}


def check(claim, runs, sources=None):
    return CHECKERS[claim["rule"]](claim, runs, sources).as_dict()


# ---------------------------------------------------------------------------------------------
# OPT rewrites: the original and the rewritten program on the same inputs
# ---------------------------------------------------------------------------------------------
OBSERVED = ("status", "value", "exc", "args_after", "kwargs_after", "stdout")


def observable(run):
    """What a run shows outside the function: its result or exception, the arguments' final
    state, its output, and the library calls it made, in order."""
    seen = {key: run.get(key) for key in OBSERVED}
    seen["calls"] = [[e[2], e[5]] for e in run.get("events", []) if e[0] == "fake"]
    return seen


def compare_outcomes(original, rewritten):
    """The runs whose observable behaviour differs, as `(entry, input, field, before, after)`."""
    differences = []
    after = {(r["entry"], r["input"]): r for r in rewritten}
    for run in original:
        if run.get("status") in ("timeout", "bad-input"):
            continue
        other = after.get((run["entry"], run["input"]))
        if other is None:
            continue
        if other.get("status") == "timeout":
            # `for v in x: x = x + [v]` ends; `x.append(v)` there never does.
            differences.append((run["entry"], run["input"], "status", run.get("status"), "timeout"))
            continue
        a, b = observable(run), observable(other)
        for key in a:
            if a[key] != b[key]:
                differences.append((run["entry"], run["input"], key, a[key], b[key]))
                break
    return differences
