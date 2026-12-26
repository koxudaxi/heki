#!/usr/bin/env python3
"""Unit tests of the oracle's checkers: for each claim kind, a synthetic trace that confirms the
claim and one that refutes it, in the event format `monitor.py` writes; and of the recorder on
real loops of the running interpreter.

`python3.15 tests/oracle/test_checkers.py`
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import checkers  # noqa: E402
import monitor  # noqa: E402
from plan import Source, normalize_api  # noqa: E402


def run(*events, status="ok"):
    return {"entry": 0, "input": 0, "status": status, "events": list(events)}


def fake(seq, api, kind, waits, detail=None, at=("app/m.py", "f", 3, 4, 1), inputs=(), output=None):
    return ["fake", seq, api, kind, waits, detail, [list(at)], list(inputs), output]


def call(site, start, end, outcome="ok", captures=None, act=0):
    return ["call", site, act, start, end, outcome, captures]


def iteration(
    loop,
    start,
    end,
    completed=True,
    start_caps=None,
    body_caps=None,
    end_caps=None,
    lines=None,
    fetch=None,
    act=0,
    entry=1,
):
    return [
        "iter",
        loop,
        act,
        entry,
        start,
        end,
        completed,
        start_caps,
        body_caps,
        end_caps,
        lines,
        start - 1 if fetch is None else fetch,
    ]


def line(
    line_id,
    start,
    end,
    before=(),
    after=(),
    muts=(),
    types=None,
    chain=None,
    names=None,
    names_after=None,
    outcome="ok",
    act=1,
    evals=None,
    evals_after=None,
    attrs_before=None,
    attrs_after=None,
):
    return [
        "line",
        line_id,
        act,
        start,
        end,
        outcome,
        chain,
        list(before),
        list(after),
        list(muts),
        types or {},
        names or {},
        names_after or {},
        evals or {},
        evals_after or {},
        attrs_before or {},
        attrs_after or {},
    ]


def lock(seq, lock_id, what):
    return fake(seq, "threading.Lock.acquire", "lock", False, [lock_id, what])


def start(seq, qualname, act=1, caller_act=0):
    return ["start", seq, act, qualname, "app/m.py", caller_act, 3]


class Eff109(unittest.TestCase):
    claim = {"id": "k0", "rule": "EFF109", "site": "c0"}

    def check(self, *events, outcome="ok"):
        result = checkers.check(self.claim, [run(*events, call("c0", 2, 6, outcome))])
        return result["checked"], [r["kind"] for r in result["refutations"]]

    def test_a_wait_for_the_held_lock_confirms(self):
        self.assertEqual(self.check(lock(1, 7, "taken"), lock(3, 7, "self"), outcome="exc"), (1, []))

    def test_a_call_returning_without_the_wait_refutes(self):
        self.assertEqual(self.check(lock(1, 7, "taken")), (1, ["returned"]))

    def test_a_call_that_raised_before_the_wait_is_not_checked(self):
        self.assertEqual(self.check(lock(1, 7, "taken"), outcome="exc"), (0, []))

    def test_no_lock_held_at_the_call_refutes(self):
        self.assertEqual(self.check(lock(1, 7, "taken"), fake(1.5, "x", "lock", False, [7, "released"])), (1, ["not-held"]))

    def test_another_lock_taken_or_the_held_one_given_back_refutes(self):
        self.assertEqual(self.check(lock(1, 7, "taken"), lock(3, 8, "taken")), (1, ["other-lock"]))
        given = fake(3, "x", "lock", False, [7, "released"])
        self.assertEqual(self.check(lock(1, 7, "taken"), given, lock(4, 7, "taken")), (1, ["given-back"]))


class Eff116(unittest.TestCase):
    claim = {"id": "k0", "rule": "EFF116", "site": "c0", "generator": "rows"}

    def check(self, *events):
        result = checkers.check(self.claim, [run(call("c0", 2, 4), *events)])
        return result["checked"], [r["kind"] for r in result["refutations"]]

    def test_a_generator_that_never_starts_confirms(self):
        self.assertEqual(self.check(start(6, "other")), (1, []))

    def test_a_body_run_by_the_call_refutes(self):
        self.assertEqual(self.check(start(3, "inner")), (1, ["body-ran"]))

    def test_the_generator_starting_later_refutes(self):
        self.assertEqual(self.check(start(6, "rows")), (1, ["iterated"]))


class Mut106(unittest.TestCase):
    def check(self, repeats, *events):
        claim = {"id": "k0", "rule": "MUT106", "loop": "L0", **({"repeated_by": "L0r"} if repeats else {})}
        result = checkers.check(claim, [run(*events)])
        return result["checked"], [r["kind"] for r in result["refutations"]]

    def item(self, entry):
        return ["iter", "L0", 1, entry, 4, 5, True, {}, {}, {}, [], 3]

    def end(self, entry, seq=6):
        return ["exhaust", "L0", 1, entry, seq]

    def batch(self, entry, start, end):
        return ["iter", "L0r", 1, entry, start, end, True, {}, {}, {}, [], start]

    def test_a_second_pass_without_items_confirms(self):
        self.assertEqual(self.check(False, self.end(1)), (1, []))

    def test_an_item_in_the_second_pass_refutes(self):
        self.assertEqual(self.check(False, self.item(1), self.end(1)), (1, ["got-items"]))

    def test_the_first_run_of_a_repeated_pass_may_get_items(self):
        self.assertEqual(self.check(True, self.item(1), self.end(1), self.end(2)), (1, []))

    def test_an_item_in_a_later_run_refutes(self):
        self.assertEqual(self.check(True, self.end(1), self.item(2), self.end(2)), (1, ["got-items"]))

    def test_the_first_run_in_each_entry_of_the_repeating_loop_may_get_items(self):
        first = [self.end(1, 2), self.batch(1, 1, 3)]
        self.assertEqual(self.check(True, *first, self.item(2), self.batch(2, 3, 7)), (0, []))
        self.assertEqual(self.check(True, *first, self.item(2), self.batch(1, 3, 7)), (1, ["got-items"]))

    def test_the_loop_the_message_names_is_recorded(self):
        import ast

        import plan

        text = "for b in xs:\n    it = iter(b)\n    for k in b:\n        while k:\n            for x in it:\n                k -= x\n"
        with tempfile.TemporaryDirectory() as root:
            with open(os.path.join(root, "m.py"), "w", encoding="utf-8") as f:
                f.write(text)
            source = plan.Source(root, "m.py")
        pos = plan._node_pos(ast.parse(text).body[0].body[1].body[0].body[0].iter)
        for line, planned in ((3, True), (4, False)):
            planner = plan.Planner.__new__(plan.Planner)
            planner.plan = {"loops": []}
            claim = {"id": "k0", "path": "m.py"}
            message = f"consumed by the previous iteration of the loop at line {line}, so"
            self.assertEqual(planner._mut106(claim, source, pos, {"message": message}), planned)
            # The entries of a `while` are not recorded, and a claim that cannot be planned leaves
            # no loop watched under the next claim's id.
            self.assertEqual([loop["for_line"] for loop in planner.plan["loops"]], [3, 5] if planned else [])


class AwaitedCalls(unittest.TestCase):
    def test_an_awaited_call_ends_after_its_await(self):
        import dis

        async def outer(f):
            v = await f()
            return v

        instructions = list(dis.get_instructions(outer))
        [(call_off, (inside, after))] = monitor.awaited_calls(instructions).items()
        by_off = {i.offset: i for i in instructions}
        self.assertTrue(by_off[call_off].opname.startswith("CALL"))
        self.assertIn("GET_AWAITABLE", {by_off[o].opname for o in inside})
        self.assertEqual(max(inside) < after, True)
        self.assertEqual(by_off[max(inside)].opname, "END_SEND")


class Mut115(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "MUT115",
        "line_id": "N0",
        "copy_line_id": "Nc0",
        "changes": [
            {"held": '(options)["bases"]', "copy": 'result["bases"]', "changed": 'result["bases"]', "kind": "call"}
        ],
    }

    def copy(self, start, held=7, in_copy=7, act=1):
        return line(
            "Nc0",
            start,
            start + 1,
            act=act,
            evals={'(options)["bases"]': [held, "list", {"list": []}]},
            evals_after={'result["bases"]': [in_copy, "list", {"list": []}]},
        )

    def change(self, start, changed=7, before=(), after=("x",), muts=(), act=1, outcome="ok"):
        snap = lambda items: {"list": list(items)}  # noqa: E731
        return line(
            "N0",
            start,
            start + 1,
            act=act,
            outcome=outcome,
            muts=muts,
            evals={'result["bases"]': [changed, "list", snap(before)]},
            evals_after={'result["bases"]': [changed, "list", snap(after)]},
        )

    def test_a_change_of_the_object_the_original_held_confirms(self):
        result = checkers.check(self.claim, [run(self.copy(1), self.change(3))])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_method_changing_it_to_equal_contents_confirms(self):
        trace = run(self.copy(1), self.change(3, before=("x",), after=("x",), muts=[[7, "sort", "list"]]))
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"], [])

    def test_another_object_refutes_still_shared(self):
        refutation = checkers.check(self.claim, [run(self.copy(1), self.change(3, changed=9))])["refutations"][0]
        self.assertEqual(refutation["kind"], "not-the-copied-object")
        self.assertTrue(refutation["premise"].startswith("Still shared"))

    def test_a_copy_holding_another_object_refutes_shallow_copy(self):
        refutation = checkers.check(self.claim, [run(self.copy(1, in_copy=8), self.change(3))])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Shallow copy"))

    def test_a_line_changing_nothing_refutes_changed_below_the_copy(self):
        trace = run(self.copy(1), self.change(3, before=("x",), after=("x",)))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Changed below the copy"))

    def test_only_completed_lines_after_a_copy_in_the_same_activation_count(self):
        trace = run(
            self.change(1),
            self.copy(3, act=2),
            self.change(5),
            self.change(7, changed=9, outcome="exc"),
        )
        self.assertEqual(checkers.check(self.claim, [trace])["checked"], 0)

    def test_a_store_leaving_equal_contents_confirms(self):
        claim = dict(self.claim, changes=[dict(self.claim["changes"][0], kind="store")])
        trace = run(self.copy(1), self.change(3, before=("x",), after=("x",)))
        self.assertEqual(checkers.check(claim, [trace])["refutations"], [])

    def test_an_augmented_assignment_changes_a_container_target_or_stores_into_its_holder(self):
        claim = dict(
            self.claim,
            changes=[
                {"held": '(o)["k"]["n"]', "copy": 'c["k"]["n"]', "changed": 'c["k"]["n"]', "kind": "inplace"},
                {"held": '(o)["k"]', "copy": 'c["k"]', "changed": 'c["k"]', "kind": "store"},
            ],
        )
        copy = line(
            "Nc0",
            1,
            2,
            evals={'(o)["k"]["n"]': [5, "int", 1], '(o)["k"]': [7, "dict", {}]},
            evals_after={'c["k"]["n"]': [5, "int", 1], 'c["k"]': [7, "dict", {}]},
        )
        stored = line("N0", 3, 4, evals={'c["k"]["n"]': [5, "int", 1], 'c["k"]': [7, "dict", {}]})
        self.assertEqual(checkers.check(claim, [run(copy, stored)])["refutations"], [])
        elsewhere = line("N0", 3, 4, evals={'c["k"]["n"]': [5, "int", 1], 'c["k"]': [9, "dict", {}]})
        refutation = checkers.check(claim, [run(copy, elsewhere)])["refutations"][0]
        self.assertEqual(refutation["kind"], "not-the-copied-object")

    def test_paths_heki_cannot_load_without_running_code_are_not_checked(self):
        copy = line("Nc0", 1, 2, evals={'(options)["bases"]': None})
        self.assertEqual(checkers.check(self.claim, [run(copy, self.change(3))])["checked"], 0)


class Eff101(unittest.TestCase):
    claim = {"id": "k0", "rule": "EFF101", "site": "c0", "witnesses": ["time.sleep"]}

    def test_a_wait_inside_every_returning_call_confirms(self):
        trace = run(fake(2, "time.sleep", "sleep", True, "1"), call("c0", 1, 3))
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_call_that_raised_is_not_an_instance(self):
        trace = run(call("c0", 1, 3, outcome="exc"))
        self.assertEqual(checkers.check(self.claim, [trace])["checked"], 0)

    def test_a_return_without_a_catalog_call_refutes_every_return(self):
        trace = run(fake(5, "time.sleep", "sleep", True), call("c0", 1, 3))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertEqual(refutation["kind"], "no-wait")
        self.assertTrue(refutation["premise"].startswith("Every return"))

    def test_a_call_that_returned_at_once_refutes_waits(self):
        trace = run(fake(2, "time.sleep", "sleep", False, "0"), call("c0", 1, 3))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Waits"))

    def test_another_waiting_call_than_the_named_one_refutes_the_witness(self):
        trace = run(fake(2, "requests.get", "net", True), call("c0", 1, 3))
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "witness")

    def test_a_computed_argument_that_returns_at_once_is_an_r6_violation(self):
        source = _source("import time\n\n\ndef f():\n    time.sleep(compute())\n")
        trace = run(
            fake(2, "time.sleep", "sleep", False, "0", at=("app/m.py", "f", 5, 4, 1)), call("c0", 1, 3)
        )
        result = checkers.check(self.claim, [trace], {"app/m.py": source})
        self.assertEqual(result["refutations"], [])
        self.assertEqual(result["violations"][0]["assumption"], "R6")

    def test_a_module_constant_that_returns_at_once_is_heki_s(self):
        source = _source("import time\nPAUSE = 0\n\n\ndef f():\n    time.sleep(PAUSE)\n")
        trace = run(
            fake(2, "time.sleep", "sleep", False, "0", at=("app/m.py", "f", 6, 4, 1)), call("c0", 1, 3)
        )
        result = checkers.check(self.claim, [trace], {"app/m.py": source})
        self.assertEqual(len(result["refutations"]), 1)


class Eff105(unittest.TestCase):
    claim = {"id": "k0", "rule": "EFF105", "site": "c0", "witnesses": ["os.path.isfile"]}

    def test_a_file_system_call_inside_every_returning_call_confirms(self):
        trace = run(fake(2, "os.path.isfile", "fs", True), call("c0", 1, 3))
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_return_without_a_file_system_call_refutes_every_return(self):
        trace = run(fake(5, "os.path.isfile", "fs", True), call("c0", 1, 3))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertEqual(refutation["kind"], "no-file-system")
        self.assertTrue(refutation["premise"].startswith("Every return"))

    def test_a_call_that_answered_without_the_file_system_refutes_touches(self):
        trace = run(fake(2, "os.path.isjunction", "fs", False), call("c0", 1, 3))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Touches the file system"))

    def test_another_file_system_call_than_the_named_one_refutes_the_witness(self):
        trace = run(fake(2, "os.path.getsize", "fs", True), call("c0", 1, 3))
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "witness")


class Eff102(unittest.TestCase):
    claim = {"id": "k0", "rule": "EFF102", "site": "c0", "loop": "L0", "witnesses": ["requests.get"]}

    def test_a_client_on_every_completed_iteration_confirms(self):
        trace = run(
            fake(3, "requests.get", "client", False),
            iteration("L0", 1, 5),
            iteration("L0", 6, 9, completed=False),
        )
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_returned_call_without_a_client_refutes_allocates(self):
        trace = run(call("c0", 2, 4), iteration("L0", 1, 5))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertEqual(refutation["kind"], "no-client")
        self.assertIn("Allocates", refutation["premise"])

    def test_another_client_than_the_named_one_refutes_the_witness(self):
        trace = run(fake(3, "requests.Session", "client", False), iteration("L0", 1, 5))
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "witness")


class Eff103(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "EFF103",
        "site": "c0",
        "loop": "L0",
        "witnesses": ["sqlite3.cursor.execute"],
    }

    def test_a_statement_on_every_completed_iteration_confirms(self):
        trace = run(
            fake(3, "sqlite3.Cursor.execute", "db_stmt", True),
            iteration("L0", 1, 5),
            iteration("L0", 6, 9, completed=False),
        )
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_completed_iteration_without_a_statement_refutes(self):
        trace = run(
            fake(3, "sqlite3.Cursor.execute", "db_stmt", True), iteration("L0", 1, 5), iteration("L0", 6, 9)
        )
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertEqual(refutation["kind"], "no-statement")
        self.assertTrue(refutation["premise"].startswith("Every iteration"))

    def test_another_statement_than_the_named_one_refutes_the_witness(self):
        trace = run(fake(3, "psycopg2.extensions.Cursor.execute", "db_stmt", True), iteration("L0", 1, 5))
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "witness")


class Data101(unittest.TestCase):
    claim = {"id": "k0", "rule": "DATA101", "loop": "L0", "target": "acc"}

    def test_a_value_rebuilt_from_the_previous_one_confirms(self):
        trace = run(
            fake(3, "numpy.append", "realloc", False, inputs=[10, 11], output=12),
            iteration(
                "L0", 1, 5, start_caps={"acc": [10, "FakeArray", {}]}, end_caps={"acc": [12, "FakeArray", {}]}
            ),
        )
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_value_built_from_another_one_refutes(self):
        trace = run(
            fake(3, "numpy.append", "realloc", False, inputs=[20, 11], output=12),
            iteration(
                "L0", 1, 5, start_caps={"acc": [10, "FakeArray", {}]}, end_caps={"acc": [12, "FakeArray", {}]}
            ),
        )
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "not-rebuilt")

    def test_an_iteration_without_a_reallocation_refutes(self):
        trace = run(
            iteration(
                "L0", 1, 5, start_caps={"acc": [10, "FakeArray", {}]}, end_caps={"acc": [10, "FakeArray", {}]}
            )
        )
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Every iteration"))


class Mut110(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "MUT110",
        "site": "c0",
        "line_id": "N0",
        "target": "values",
        "hops": [["app/m.py", 10]],
        "change": ["app/m.py", 4],
        "receivers": ["xs"],
        "stores": [],
        "augs": [],
    }
    chain = [["app/m.py", "helper", 4, 8, 2], ["app/m.py", "entry", 10, 4, 1]]

    def test_the_caller_s_object_changed_at_the_line_confirms(self):
        trace = run(
            line(
                "N0",
                3,
                5,
                before=[[7, "list", {"list": [1]}]],
                after=[[7, "list", {"list": [1, 2]}]],
                muts=[[7, "append", "list"]],
                chain=self.chain,
                act=2,
            ),
            call("c0", 2, 6, captures={"values": [7, "list", {}]}, act=1),
        )
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_line_reached_through_other_calls_is_not_an_instance(self):
        other = [["app/m.py", "helper", 4, 8, 2], ["app/m.py", "elsewhere", 30, 4, 1]]
        trace = run(
            line("N0", 3, 5, chain=other, act=2),
            call("c0", 2, 6, captures={"values": [7, "list", {}]}, act=1),
        )
        self.assertEqual(checkers.check(self.claim, [trace])["checked"], 0)

    def test_the_line_changing_another_object_refutes(self):
        trace = run(
            line(
                "N0",
                3,
                5,
                before=[[7, "list", {"list": [1]}], [8, "list", {"list": []}]],
                after=[[7, "list", {"list": [1]}], [8, "list", {"list": [2]}]],
                muts=[[8, "append", "list"]],
                chain=self.chain,
                act=2,
            ),
            call("c0", 2, 6, captures={"values": [7, "list", {}]}, act=1),
        )
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertEqual(refutation["kind"], "not-changed")
        self.assertTrue(refutation["premise"].startswith("Passed as itself"))

    def test_a_subscript_store_that_leaves_the_same_value_still_changes_in_place(self):
        claim = dict(self.claim, receivers=[], stores=["xs"])
        trace = run(
            line(
                "N0",
                3,
                5,
                before=[[7, "list", {"list": [1]}]],
                after=[[7, "list", {"list": [1]}]],
                chain=self.chain,
                names={"xs": 7},
                names_after={"xs": 7},
                act=2,
            ),
            call("c0", 2, 6, captures={"values": [7, "list", {}]}, act=1),
        )
        self.assertEqual(checkers.check(claim, [trace])["refutations"], [])


def kept_line(line_id, start, end, before, after, muts=(), act=1, outcome="ok"):
    """A `line` event of a kept-value claim's write, with the facts before and after it."""
    event = line(line_id, start, end, muts=muts, act=act, outcome=outcome)
    return [*event, {"before": before, "after": after}]


def kept_state(kept=70, attr=(80, "a"), cached=True, plain=True, has=True, klass="Parser"):
    return {
        "self": 60,
        "kept": kept,
        "attr": list(attr) if attr is not None else None,
        "class": klass,
        "mro": [klass, "object"],
        "has": has,
        "cached": cached,
        "plain": plain,
    }


class Mut101(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "MUT101",
        "line_id": "N0",
        "ret": "R0",
        "writer_ret": "W0",
        "prop": "features",
        "attr": "raw",
        "getter": "Parser.features",
        "rebinds": True,
    }

    def trace(self, before=None, after=None, loads=True, kept_at_return=70, muts=()):
        events = [
            ["start", 1, 2, "Parser.features", "app/m.py", 0, 3],
            ["load", 2, 2, 60, "raw"] if loads else ["load", 2, 2, 60, "other"],
            ["ret", "R0", 2, 3, 70, "str", "str", 60],
            kept_line("N0", 5, 6, before or kept_state(), after or kept_state(attr=(81, "b")), muts=muts),
        ]
        if kept_at_return is not False:
            events.append(["kept_ret", "W0", 1, 9, 60, kept_at_return])
        return run(*events)

    def premises(self, trace):
        return [r["premise"].split(":")[0] for r in checkers.check(self.claim, [trace])["refutations"]]

    def test_a_kept_value_the_getter_computed_from_the_attribute_confirms(self):
        result = checkers.check(self.claim, [self.trace()])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_an_instance_holding_no_value_is_no_instance(self):
        result = checkers.check(self.claim, [self.trace(before=kept_state(kept=None))])
        self.assertEqual(result["checked"], 0)

    def test_a_class_without_the_property_is_no_instance(self):
        result = checkers.check(self.claim, [self.trace(before=kept_state(has=False, cached=False))])
        self.assertEqual(result["checked"], 0)

    def test_another_descriptor_under_the_name_refutes_cached_property(self):
        self.assertEqual(self.premises(self.trace(before=kept_state(cached=False))), ["Cached property"])

    def test_a_value_the_getter_did_not_return_refutes_cached_property(self):
        self.assertEqual(self.premises(self.trace(before=kept_state(kept=71))), ["Cached property"])

    def test_a_run_of_the_getter_without_the_load_refutes_reads_on_every_path(self):
        self.assertEqual(self.premises(self.trace(loads=False)), ["Reads on every path"])

    def test_a_store_that_runs_code_refutes_plain_write(self):
        self.assertEqual(self.premises(self.trace(before=kept_state(plain=False))), ["Plain write"])

    def test_an_in_place_change_that_changes_nothing_refutes_plain_write(self):
        claim = dict(self.claim, rebinds=False)
        trace = self.trace(after=kept_state())
        refutations = checkers.check(claim, [trace])["refutations"]
        self.assertEqual([r["premise"].split(":")[0] for r in refutations], ["Plain write"])
        changed = self.trace(after=kept_state(), muts=[[80, "append", "list"]])
        self.assertEqual(checkers.check(claim, [changed])["refutations"], [])

    def test_a_run_of_the_getter_on_another_instance_returning_the_same_object_is_not_its_run(self):
        # `a.features`, then `b.features` returning the same object without loading `a.raw`.
        trace = self.trace()
        trace["events"][3:3] = [
            ["start", 4, 3, "Parser.features", "app/m.py", 0, 4],
            ["load", 3, 4, 61, "raw"],
            ["ret", "R0", 3, 4, 70, "str", "str", 61],
        ]
        self.assertEqual(self.premises(trace), [])

    def test_a_value_gone_at_the_normal_return_refutes_kept_to_the_return(self):
        self.assertEqual(self.premises(self.trace(kept_at_return=None)), ["Kept to the return"])

    def test_a_writer_that_raised_makes_no_claim_about_the_return(self):
        self.assertEqual(self.premises(self.trace(kept_at_return=False)), [])


class Mut111(unittest.TestCase):
    claim = {"id": "k0", "rule": "MUT111", "line_id": "N0", "prop": "features", "getter": "Parser.features"}

    def test_a_read_of_the_getters_property_confirms(self):
        trace = run(kept_line("N0", 1, 2, kept_state(), kept_state()))
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_an_object_without_the_cached_property_refutes(self):
        trace = run(kept_line("N0", 1, 2, kept_state(cached=False), kept_state(cached=False)))
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Runs the writer"))


class Mut118(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "MUT118",
        "line_id": "N0",
        "original": "item",
        "copy": "copied",
        "attr": "value",
        "class_qualname": "Spec",
    }
    classes = ["app.s0.Spec", "builtins.object"]

    def deep_copy(self, held_type, kept, classes=None):
        before = {"item.value": [10, classes or self.classes, 77, held_type]}
        after = {"copied.value": [11, classes or self.classes, 77 if kept else 88, held_type]}
        return run(line("N0", 2, 9, attrs_before=before, attrs_after=after))

    def test_a_copy_holding_a_new_object_confirms(self):
        result = checkers.check(self.claim, [self.deep_copy("object", kept=False)])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_copy_keeping_the_sentinel_refutes_deep_copied(self):
        result = checkers.check(self.claim, [self.deep_copy("object", kept=True)])
        self.assertEqual(result["refutations"][0]["kind"], "sentinel-kept")
        self.assertTrue(result["refutations"][0]["premise"].startswith("Deep-copied"))

    def test_an_instance_holding_another_value_is_no_instance_of_the_claim(self):
        result = checkers.check(self.claim, [self.deep_copy("int", kept=True)])
        self.assertEqual((result["checked"], result["refutations"]), (0, []))

    def test_a_line_that_ends_before_the_copy_is_bound_checks_nothing(self):
        before = {"item.value": [10, self.classes, 77, "object"]}
        trace = run(line("N0", 2, 9, attrs_before=before, attrs_after={"copied.value": None}))
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (0, []))

    def test_a_deep_copy_over_several_lines_is_not_mapped(self):
        import ast

        import plan

        for text, mapped in [
            ("import copy\n\ndef f(item):\n    copied = copy.deepcopy(item)\n    return copied\n", True),
            ("import copy\n\ndef f(item):\n    copied = copy.deepcopy(\n        item\n    )\n    return copied\n", False),
        ]:
            source = _source(text)
            call = next(n for n in ast.walk(source.tree) if isinstance(n, ast.Call))
            pos = (call.lineno, call.col_offset, call.end_lineno, call.end_col_offset)
            claim = {"id": "k0", "path": "app/m.py"}
            got = plan.Planner("/")._mut118(claim, source, pos, {"target": "Spec.value"})
            self.assertEqual(bool(got), mapped, text)

    def test_an_object_of_another_class_violates_r2(self):
        classes = ["app.s0.Other", "builtins.object"]
        result = checkers.check(self.claim, [self.deep_copy("object", kept=True, classes=classes)])
        self.assertEqual(result["refutations"], [])
        self.assertEqual(result["violations"][0]["assumption"], "R2")


def lost(facts, outcome="ok"):
    full = {"made": None, "method": None, "store": None, "held": None, "results": {}}
    full.update(facts)
    return ["lost", "N0", 1, 2, 9, outcome, full]


class Mut119(unittest.TestCase):
    method = {"id": "k0", "rule": "MUT119", "line_id": "N0", "form": "method", "base": "call"}
    store = {"id": "k0", "rule": "MUT119", "line_id": "N0", "form": "store", "base": "call"}
    sort = ["sort", True, None]

    def held(self, count, named=()):
        return {"held": count, "holders": ["list"], "named": list(named), "type": ["builtins", "list"]}

    def check(self, claim, *events):
        result = checkers.check(claim, [run(*events)])
        return result["checked"], [(f["kind"], f["premise"].split(":")[0]) for f in result["refutations"]]

    def test_an_object_nothing_holds_confirms(self):
        facts = {"method": self.sort, **self.held(0), "results": {"env": [True, "NoneType"], "out[k]": None}}
        self.assertEqual(self.check(self.method, lost(facts)), (1, []))

    def test_an_object_still_held_refutes_new_object(self):
        facts = {"method": self.sort, **self.held(1)}
        self.assertEqual(self.check(self.method, lost(facts)), (1, [("still-held", "New object")]))

    def test_a_name_the_statement_binds_refutes_unnamed(self):
        facts = {"method": self.sort, **self.held(1, named=["items"])}
        self.assertEqual(self.check(self.method, lost(facts)), (1, [("still-held", "Unnamed")]))

    def test_a_method_of_the_program_or_no_changing_method_refutes_changed_in_place(self):
        for method in (["sort", False, "Log.sort"], ["copy", False, None]):
            facts = {"method": method, **self.held(0)}
            self.assertEqual(self.check(self.method, lost(facts)), (1, [("not-changed-in-place", "Changed in place")]))

    def test_an_item_assignment_running_the_programs_setitem_refutes_changed_in_place(self):
        facts = {"store": "Log.__setitem__", **self.held(0)}
        self.assertEqual(self.check(self.store, lost(facts)), (1, [("not-changed-in-place", "Changed in place")]))

    def test_a_target_holding_another_value_refutes_changed_in_place(self):
        facts = {"method": ["pop", True, None], **self.held(0), "results": {"top": [False, "int"]}}
        self.assertEqual(self.check(self.method, lost(facts)), (1, [("result-not-none", "Changed in place")]))

    def test_a_value_of_a_class_named_nonetype_is_not_none(self):
        facts = {"method": ["pop", True, None], **self.held(0), "results": {"top": [False, "NoneType"]}}
        self.assertEqual(self.check(self.method, lost(facts)), (1, [("result-not-none", "Changed in place")]))

    def test_an_object_the_line_did_not_see_counts_when_a_builtin_made_it(self):
        display = dict(self.store, base="display")
        self.assertEqual(self.check(display, lost({})), (1, []))
        self.assertEqual(self.check(self.store, lost({"made": ["call", "dict", True]})), (1, []))
        self.assertEqual(self.check(self.store, lost({"made": ["call", "_Environ.copy", False]})), (0, []))
        sliced = dict(self.store, base="slice")
        self.assertEqual(self.check(sliced, lost({"made": ["slice", "list", True]})), (1, []))
        self.assertEqual(self.check(sliced, lost({"made": ["slice", "Rows", False]})), (0, []))

    def test_a_method_that_did_not_run_or_a_line_that_raised_checks_nothing(self):
        self.assertEqual(self.check(self.method, lost({})), (0, []))
        self.assertEqual(self.check(self.method, lost({"method": self.sort, **self.held(1)}, outcome="exc")), (0, []))

    def test_the_change_maps_when_it_is_a_statement_alone_on_its_line(self):
        import plan

        for text, reported, mapped in [
            ("def f(xs):\n    list(xs).sort()\n", "list(xs).sort()", "method"),
            ("def f(xs, out, k):\n    out[k] = list(xs).sort()\n", "list(xs).sort()", "method"),
            ("def f(t):\n    t.env['a'] = 1\n", "t.env['a'] = 1", "store"),
            ("def f(t):\n    del t.env['a']\n", "t.env['a']", "delete"),
            ("def f(xs):\n    list(xs).sort(); g()\n", "list(xs).sort()", None),
            ("def f(xs):\n    list(xs).sort(\n    )\n", "list(xs).sort(\n    )", None),
            ("def f(xs):\n    top = list(xs).sort() or 0\n", "list(xs).sort()", None),
            ("def f(k):\n    {'a': []}['a'] += [k]\n", "{'a': []}['a'] += [k]", None),
        ]:
            start = text.index(reported)
            end = start + len(reported)
            pos = (
                text[:start].count("\n") + 1,
                start - text.rindex("\n", 0, start) - 1,
                text[:end].count("\n") + 1,
                end - text.rindex("\n", 0, end) - 1,
            )
            claim = {"id": "k0", "path": "app/m.py"}
            got = plan.Planner("/")._mut119(claim, _source(text), pos, {"target": "list.sort"})
            self.assertEqual(claim.get("form") if got else None, mapped, text)


class RecordedLostChanges(unittest.TestCase):
    """The plan of `MUT119` claims and the recorder on real changes: an object nothing holds
    confirms the claim; a getter's field, a name the statement binds, and a subclass's change
    refute it."""

    SOURCE = (
        "class Log(dict):\n"
        "    def update(self, *args, **kwargs):\n"
        "        return super().update(*args, **kwargs)\n"
        "IT = iter([1, 2])\n"
        "class Items:\n"
        "    def __iter__(self):\n"
        "        return IT\n"
        "class Task:\n"
        "    def __init__(self):\n"
        "        self.kept = {}\n"
        "    @property\n"
        "    def env(self):\n"
        "        return {}\n"
        "    @property\n"
        "    def field(self):\n"
        "        return self.kept\n"
        "def run(xs, out, k, t):\n"
        "    env = dict(a=1).update(b=2)\n"
        "    out[k] = list(xs).extend(xs)\n"
        "    t.env['a'] = 1\n"
        "    {}[k] = 1\n"
        "    xs[:][0] = 9\n"
        "    t.field['a'] = 1\n"
        "    (items := list(xs)).sort()\n"
        "    Log().update(a=1)\n"
        "    list(Items())[0] = 9\n"
        "    return env, items\n"
    )
    CHANGES = [
        ("dict(a=1).update(b=2)", "dict.update"),
        ("list(xs).extend(xs)", "list.extend"),
        ("t.env['a'] = 1", "dict.__setitem__"),
        ("{}[k] = 1", "dict.__setitem__"),
        ("xs[:][0] = 9", "list.__setitem__"),
        ("t.field['a'] = 1", "dict.__setitem__"),
        ("(items := list(xs)).sort()", "list.sort"),
        ("Log().update(a=1)", "dict.update"),
        ("list(Items())[0] = 9", "list.__setitem__"),
    ]

    def test_what_holds_the_changed_object_when_the_line_ends(self):
        import importlib
        import tempfile

        import plan

        root = os.path.realpath(tempfile.mkdtemp(prefix="oracle-lost-"))
        with open(os.path.join(root, "lost_mod.py"), "w", encoding="utf-8") as f:
            f.write(self.SOURCE)
        reports = []
        for text, target in self.CHANGES:
            start = self.SOURCE.index(text)
            reports.append(
                {
                    "rule_code": "MUT119",
                    "certainty": "exact",
                    "path": "lost_mod.py",
                    "line": self.SOURCE[:start].count("\n") + 1,
                    "column": 5,
                    "span": {"start": start, "end": start + len(text)},
                    "message": "lost",
                    "target": target,
                }
            )
        planner = plan.build(root, reports)
        self.assertEqual(planner.unmapped, [])
        recorder = monitor.Recorder(root, planner.plan)
        sys.path.insert(0, root)
        try:
            module = importlib.import_module("lost_mod")
            recorder.install()
            recorder.begin_run()
            module.run([2, 1], {}, "k", module.Task())
            trace = run(*recorder.end_run())
        finally:
            recorder.uninstall()
            sys.path.remove(root)
        self.assertEqual(recorder.errors, [])
        found = []
        for claim in planner.claims:
            result = checkers.check(claim, [trace])
            found.append((result["checked"], [f["premise"].split(":")[0] for f in result["refutations"]]))
        self.assertEqual(
            found,
            [
                (1, []),
                (1, []),
                (1, []),
                (1, []),
                (1, []),
                (1, ["New object"]),
                (1, ["Unnamed"]),
                (1, ["Changed in place"]),
                (1, []),
            ],
        )


class Mut114(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "MUT114",
        "ret": "R0",
        "line_id": "N0",
        "receivers": ["result"],
        "stores": [],
        "augs": ["result"],
    }

    def test_changing_what_the_cached_function_returned_confirms(self):
        trace = run(
            ["ret", "R0", 3, 2, 50, "list"],
            line(
                "N0",
                4,
                6,
                before=[[50, "list", {}]],
                after=[[50, "list", {"x": 1}]],
                muts=[[50, "append", "list"]],
            ),
        )
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_an_augmented_assignment_on_the_same_object_confirms_without_a_visible_change(self):
        trace = run(
            ["ret", "R0", 3, 2, 50, "set", "set"],
            line(
                "N0",
                4,
                6,
                before=[[50, "set", {}]],
                after=[[50, "set", {}]],
                names={"result": 50},
                names_after={"result": 50},
            ),
        )
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"], [])

    def test_a_subclass_override_that_changes_nothing_refutes_changed_in_place(self):
        trace = run(
            ["ret", "R0", 3, 2, 50, "Frozen", "list"],
            line(
                "N0",
                4,
                6,
                before=[[50, "Frozen", {}]],
                after=[[50, "Frozen", {}]],
                names={"result": 50},
                names_after={"result": 50},
            ),
        )
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertTrue(refutation["premise"].startswith("Changed in place"))

    def test_changing_a_fresh_object_refutes_same_object(self):
        trace = run(
            ["ret", "R0", 3, 2, 50, "list"],
            line(
                "N0",
                4,
                6,
                before=[[60, "list", {}]],
                after=[[60, "list", {"x": 1}]],
                muts=[[60, "append", "list"]],
            ),
        )
        refutation = checkers.check(self.claim, [trace])["refutations"][0]
        self.assertEqual(refutation["kind"], "not-cached-object")
        self.assertTrue(refutation["premise"].startswith("Same object"))

    def test_changing_a_cached_object_of_another_kind_refutes_container_kind(self):
        trace = run(
            ["ret", "R0", 3, 2, 50, "deque", "deque"], line("N0", 4, 6, muts=[[50, "append", "deque"]])
        )
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "not-container")


class OptType(unittest.TestCase):
    claim = {"id": "k0", "rule": "OPT101", "line_id": "N0", "type_name": "x", "expected_types": ["list"]}

    def test_a_builtin_list_confirms(self):
        result = checkers.check(self.claim, [run(line("N0", 1, 2, types={"x": "list"}))])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_list_subclass_refutes(self):
        result = checkers.check(self.claim, [run(line("N0", 1, 2, types={"x": "MyList@app.m"}))])
        self.assertEqual(result["refutations"][0]["kind"], "not-exact-type")


class Opt113(unittest.TestCase):
    claim = {
        "id": "k0",
        "rule": "OPT113",
        "inner": "L0i",
        "outer": "L0o",
        "allowed_lines": [5, 6],
        "test_lines": [6],
        "keys": ["a.k", "b.k"],
        "inner_names": ["b"],
    }

    def body(self, item, outer_key, inner_key):
        return {"key:a.k": [outer_key, True], "key:b.k": [inner_key, True], "b": [item, "B", {}]}

    def test_an_idle_mismatch_confirms(self):
        trace = run(
            iteration("L0i", 2, 4, body_caps=self.body(100, 1, 2), lines=[5, 6]),
            iteration("L0i", 5, 9, body_caps=self.body(101, 1, 1), lines=[5, 6, 7]),
            ["exhaust", "L0i", 0, 1, 10],
        )
        result = checkers.check(self.claim, [trace])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_a_statement_on_a_mismatch_refutes(self):
        trace = run(iteration("L0i", 2, 4, body_caps=self.body(100, 1, 2), lines=[4, 5, 6]))
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "busy-on-mismatch")

    def test_project_code_advancing_the_inner_loop_refutes(self):
        trace = run(
            ["resume", 3, 5, "gen", "app/m.py"],
            iteration("L0i", 4, 6, fetch=2, body_caps=self.body(100, 1, 2), lines=[5, 6]),
        )
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "code-on-mismatch")

    def test_a_key_load_running_project_code_refutes(self):
        trace = run(
            ["start", 3, 5, "B.k", "app/m.py", 0, 6],
            iteration("L0i", 2, 4, body_caps={"b": [100, "B", {}]}, lines=[5, 6]),
        )
        self.assertEqual(checkers.check(self.claim, [trace])["refutations"][0]["kind"], "key-runs-code")

    def test_a_different_inner_collection_on_a_later_outer_iteration_refutes(self):
        trace = run(
            iteration("L0i", 2, 3, entry=1, body_caps=self.body(100, 1, 1), lines=[5, 6, 7]),
            ["exhaust", "L0i", 0, 1, 4],
            iteration("L0i", 5, 6, entry=2, body_caps=self.body(100, 2, 1), lines=[5, 6]),
            iteration("L0i", 7, 8, entry=2, body_caps=self.body(101, 2, 3), lines=[5, 6]),
            ["exhaust", "L0i", 0, 2, 9],
        )
        kinds = [r["kind"] for r in checkers.check(self.claim, [trace])["refutations"]]
        self.assertIn("collection-changed", kinds)


class Rewrites(unittest.TestCase):
    def outcome(self, value, status="ok", calls=()):
        return {
            "entry": 0,
            "input": 0,
            "status": status,
            "value": value,
            "events": [fake(1, api, "net", True, d) for api, d in calls],
        }

    def test_the_same_behaviour_confirms(self):
        self.assertEqual(checkers.compare_outcomes([self.outcome(1)], [self.outcome(1)]), [])

    def test_another_result_refutes(self):
        self.assertEqual(checkers.compare_outcomes([self.outcome(1)], [self.outcome(2)])[0][2], "value")

    def test_another_library_call_refutes(self):
        diff = checkers.compare_outcomes([self.outcome(1, calls=[("requests.get", "a")])], [self.outcome(1)])
        self.assertEqual(diff[0][2], "calls")

    def test_a_rewrite_that_never_ends_refutes(self):
        diff = checkers.compare_outcomes([self.outcome(1)], [self.outcome(None, status="timeout")])
        self.assertEqual(diff[0][2:], ("status", "ok", "timeout"))


class Helpers(unittest.TestCase):
    def test_catalog_names_compare_across_constructor_forms(self):
        self.assertEqual(normalize_api("sqlite3.connect(file).cursor().execute"), "sqlite3.cursor.execute")
        self.assertEqual(normalize_api('sqlite3.connect(":memory:").execute'), "sqlite3.connection.execute")
        self.assertEqual(
            normalize_api("psycopg2.extensions.cursor.execute"), "psycopg2.extensions.cursor.execute"
        )

    def test_static_attribute_loads_run_no_code(self):
        class Plain:
            def __init__(self):
                self.k = 1

        class WithProperty:
            @property
            def k(self):
                raise AssertionError("ran")

        self.assertEqual(monitor.static_eval("a.k", {"a": Plain()}), 1)
        self.assertIs(monitor.static_eval("a.k", {"a": WithProperty()}), monitor.UNKNOWN)
        self.assertEqual(monitor.static_eval('a["k"]', {"a": {"k": 2}}), 2)

    def test_a_key_of_a_program_class_runs_no_hash_or_eq(self):
        class Key(str):
            def __hash__(self):
                raise AssertionError("ran")

        class Stored:
            def __eq__(self, other):
                raise AssertionError("ran")

            __hash__ = object.__hash__

        self.assertIs(monitor.static_eval("a[k]", {"a": {"x": 1}, "k": Key("x")}), monitor.UNKNOWN)
        self.assertIs(monitor.static_eval("a[k]", {"a": {Stored(): 1, "x": 2}, "k": "x"}), monitor.UNKNOWN)
        self.assertEqual(monitor.static_eval("a[k]", {"a": {"x": 1}, "k": "x"}), 1)

    def test_a_target_whose_key_the_statement_rebinds_is_not_read_back(self):
        import ast

        import plan

        source = _source('def f(out, k, xs):\n    out[k] = k = list(xs).sort()\n    out[k] = xs.sort()\n')
        statements = [n for n in ast.walk(source.tree) if isinstance(n, ast.Assign)]
        for statement, loaded in zip(statements, (None, "out[k]")):
            rebound = frozenset(
                n.id for n in ast.walk(statement) if isinstance(n, ast.Name) and isinstance(n.ctx, ast.Store)
            )
            self.assertEqual(plan._loaded_target(source, statement.targets[0], rebound), loaded)

    def test_a_store_in_an_inline_handler_is_not_alone_on_its_line(self):
        import ast

        import plan

        source = _source(
            "def f():\n    try:\n        g()\n    except ValueError: [1][0] = 2\n"
            "    try:\n        g()\n    except ValueError:\n        [1][0] = 2\n"
        )
        stores = [n for n in ast.walk(source.tree) if isinstance(n, ast.Assign)]
        self.assertEqual([plan._alone_on_its_line(source, n) for n in stores], [False, True])

    def test_snapshots_see_in_place_changes(self):
        items = [1, {2}]
        before = monitor.snapshot(items)
        items[1].add(3)
        self.assertNotEqual(before, monitor.snapshot(items))


class PremiseTable(unittest.TestCase):
    table = {
        "EFF101": ["On the event loop", "Every return", "Every implementation", "Waits"],
        "MUT114": ["Cached", "Keyed", "Container kind", "Same object", "Every implementation", "Changed in place"],
    }

    def test_the_generator_strips_every_premise_of_the_table(self):
        import premise_generator

        self.assertEqual(premise_generator.check_table(self.table), ["EFF101", "MUT114"])
        with self.assertRaises(premise_generator.TableError):
            premise_generator.check_table({"EFF101": ["Every return", "A premise no builder strips"]})

    def test_every_program_keeps_all_premises_or_strips_one(self):
        import premise_generator

        seen = set()
        for seed in range(200):
            project = premise_generator.generate(seed, self.table)
            premise = project.premise
            self.assertIn(premise["stripped"], [None, *self.table[premise["rule"]]])
            seen.add((premise["rule"], premise["stripped"]))
        self.assertEqual(len(seen), 5 + 7)

    def test_a_handler_off_the_event_loop_runs(self):
        import driver
        import premise_generator

        stripped = "On the event loop"
        projects = [premise_generator.generate(seed, {"EFF101": [stripped]}) for seed in range(8)]
        projects = [p for p in projects if p.premise["stripped"] == stripped]
        self.assertTrue(projects)
        for project in projects:
            with tempfile.TemporaryDirectory() as root:
                project.write(root)
                out = driver.run_child(driver.Tools(None, sys.executable), root, project.entries)
            self.assertIsNone(out["error"])
            self.assertEqual({r["status"] for r in out["runs"]}, {"ok"})
            self.assertTrue(all(r["events"] for r in out["runs"]))

    def report(self, rule):
        return {"rule_code": rule, "certainty": "exact", "path": "app/s0.py", "line": 3, "related": []}

    def test_an_exact_report_with_a_premise_stripped_refutes_it(self):
        import driver

        out = {"refutations": [], "departures": [], "premise": None}
        driver._check_stripped_premise({"rule": "EFF101", "stripped": "Waits"}, [self.report("EFF101")], out)
        self.assertEqual(out["refutations"][0]["kind"], "stripped-premise")
        self.assertEqual(out["premise"], {"rule": "EFF101", "stripped": "Waits", "exact": 1})

    def test_a_relevance_premise_is_a_departure_and_a_base_program_refutes_nothing(self):
        import driver

        out = {"refutations": [], "departures": [], "premise": None}
        driver._check_stripped_premise({"rule": "MUT114", "stripped": "Keyed"}, [self.report("MUT114")], out)
        self.assertEqual((out["refutations"], out["departures"][0]["kind"]), ([], "relevance-premise"))
        out = {"refutations": [], "departures": [], "premise": None}
        driver._check_stripped_premise({"rule": "EFF101", "stripped": None}, [self.report("EFF101")], out)
        self.assertEqual(out["refutations"], [])

    def dumped(self, rule, certainty, *premises, qualname="handle_s0_1"):
        """A report as `heki dump-open-premises` prints it."""
        open_premises = [
            {"premise": p, "cause": "c", "closer": "none", "at": None, "detail": None} for p in premises
        ]
        return {
            "rule": rule,
            "certainty": certainty,
            "path": "app/s0.py",
            "line": 3,
            "column": 5,
            "qualname": qualname,
            "open_premises": open_premises,
        }

    def test_a_heuristic_report_records_the_stripped_premise_among_its_open_ones(self):
        import driver

        out = {"unrecorded": [], "recorded_checked": 0}
        reports = [
            self.dumped("EFF101", "heuristic", "Every implementation", "Waits"),
            # Exact reports, and reports of other rules, record nothing to check.
            self.dumped("EFF101", "exact"),
            self.dumped("EFF103", "heuristic", "Sends"),
            # A report in a helper is about another claim.
            self.dumped("EFF101", "heuristic", "Origin", qualname="step_s0_2"),
        ]
        stripped = {"rule": "EFF101", "stripped": "Waits"}
        driver._check_open_premises(stripped, reports, {"handle_s0_1"}, out)
        self.assertEqual((out["unrecorded"], out["recorded_checked"]), ([], 1))

    def test_a_heuristic_report_without_the_stripped_premise_is_unrecorded(self):
        import driver

        out = {"unrecorded": [], "recorded_checked": 0}
        reports = [self.dumped("EFF101", "heuristic", "Every implementation")]
        stripped = {"rule": "EFF101", "stripped": "Every return"}
        driver._check_open_premises(stripped, reports, {"handle_s0_1"}, out)
        finding = out["unrecorded"][0]
        self.assertEqual((finding["rule"], finding["kind"]), ("EFF101", "stripped-premise-not-recorded"))
        self.assertEqual(finding["detail"]["stripped"], "Every return")

    def test_the_heuristic_reports_of_the_stripped_rule_are_checked(self):
        import driver

        out = {"unrecorded": [], "recorded_checked": 0}
        reports = [
            self.dumped("OPT101", "heuristic", "Rewrite proven safe"),
            self.dumped("OPT101", "exact"),
            self.dumped("OPT101", "heuristic"),
        ]
        stripped = {"rule": "OPT101", "stripped": "Rewrite proven safe"}
        driver._check_open_premises(stripped, reports, {"handle_s0_1"}, out)
        self.assertEqual(out["recorded_checked"], 2)
        self.assertEqual([f["detail"]["recorded"] for f in out["unrecorded"]], [[]])

    def test_every_rule_recording_open_premises_has_programs_with_a_premise_stripped(self):
        import premise_generator

        for rule in premise_generator.OPEN_PREMISE_RULES:
            self.assertIn(rule, premise_generator.STRIPS, rule)


class ImportPrograms(unittest.TestCase):
    """The programs of the import rules: every way of stripping each premise builds a project
    whose modules parse, and the run says where its import raises."""

    def programs(self, rule):
        import random

        import premise_generator

        ways = {
            "IMP102": premise_generator.IMP102_WAYS,
            "IMP104": premise_generator.IMP104_WAYS,
            "IMP201": premise_generator.IMP201_WAYS,
            "IMP302": premise_generator.IMP302_WAYS,
        }[rule]
        built = {}
        for strip in [None, *ways]:
            for seed in range(300):
                way = random.Random(seed).choice(ways[strip]) if strip else None
                if (strip, way) not in built:
                    built[(strip, way)] = premise_generator.IMPORT_BUILDERS[rule](random.Random(seed), strip)
        self.assertEqual(len(built), 1 + sum(len(w) for w in ways.values()))
        return built

    def test_every_way_builds_a_project_that_parses(self):
        import ast

        import premise_generator

        for rule in ("IMP102", "IMP104", "IMP201", "IMP302"):
            for (strip, way), program in self.programs(rule).items():
                parses = way != "lazy" or sys.version_info >= (3, 15)
                for path, text in program.files.items():
                    if path.endswith((".py", ".pyx")) and parses:
                        ast.parse(text, path)
                run = program.run()
                # The base program fails at an import of its own files for IMP102, IMP104 and IMP302.
                # IMP201 programs import cleanly at runtime; the contract is what forbids them.
                fails_earlier = rule == "IMP302" and (way == "left-out" or strip == "Not refused before")
                if fails_earlier or rule != "IMP201" and strip in (None, "Installed names", "Spelled names"):
                    self.assertTrue(run["fails_at"], (rule, way))
                else:
                    self.assertIsNone(run["fails_at"], (rule, strip, way))

    def test_the_import_rules_join_a_run_only_when_named(self):
        import premise_generator

        table = {"EFF101": ["Every return", "Every implementation", "Waits"], "IMP102": premise_generator.STRIPS["IMP102"]}
        self.assertEqual(premise_generator.check_table(table), ["EFF101", "IMP102"])
        self.assertEqual(premise_generator.ON_REQUEST, {"IMP102", "IMP104", "IMP201", "IMP302"})
        project = premise_generator.generate(3, {"IMP104": premise_generator.STRIPS["IMP104"]})
        self.assertEqual((project.entries, project.imports["entry"]), ([], "app.report"))
        self.assertIn("IMP104", project.files["heki.toml"])
        imp201_project = premise_generator.generate(1, {"IMP201": premise_generator.STRIPS["IMP201"]})
        self.assertIn("[[import-boundaries]]", imp201_project.files["heki.toml"])

    def test_the_modules_an_imp102_message_names(self):
        import import_runs

        message = (
            "`app.b` imports `helper_a` from `app.a` while `app.a` is still loading, at its import of "
            "`app.b`, and has not bound it: importing `app.a` or `app` while no module of the import "
            "cycle has loaded raises `ImportError` here"
        )
        self.assertEqual(import_runs.named_entries(message), ["app.a", "app"])

    def test_an_imp104_claim_runs_the_module_the_wheel_installs(self):
        import import_runs

        report = {"path": "src/app/report.py", "line": 3, "target": "tests.helpers", "message": ""}
        claim = import_runs._claim("IMP104", report, {"source_root": "src"})
        self.assertEqual((claim["module"], claim["at"]), ("app.report", ["app/report.py", 3]))
        report = {"path": "app/__init__.py", "line": 1, "target": "tests.helpers", "message": ""}
        claim = import_runs._claim("IMP104", report, {"source_root": ""})
        self.assertEqual((claim["module"], claim["at"]), ("app", ["app/__init__.py", 1]))

    def test_an_imp302_claim_runs_the_base_module_and_misses_the_module_of_the_extra(self):
        import import_runs

        message = (
            "`<module>` imports `ruamel.yaml` while `app.store` loads, which importing `app` loads, and the project "
            "declares `ruamel-yaml`, which provides it, only in the extra `more`: `import app` needs it, and an "
            "installation without extras has no such distribution, as `uv.lock` resolves"
        )
        report = {"path": "src/app/store.py", "line": 2, "target": "ruamel-yaml", "message": message}
        claim = import_runs._claim("IMP302", report, {"source_root": "src"})
        self.assertEqual((claim["module"], claim["target"], claim["at"]), ("app", "ruamel.yaml", ["app/store.py", 2]))
        run = self.run_of("app", "ModuleNotFoundError", ["app/store.py", 2], name="ruamel")
        self.assertEqual(checkers.check(claim, [run])["refutations"], [])
        self.assertEqual([f["kind"] for f in checkers.check(claim, [self.run_of("app")])["refutations"]], ["import-completes"])

    def test_an_imp302_program_installs_what_its_lock_resolves(self):
        import tomllib

        for (strip, way), program in self.programs("IMP302").items():
            project = tomllib.loads(program.files["pyproject.toml"])["project"]
            lock = tomllib.loads(program.files.get("uv.lock", ""))
            packages = {package["name"] for package in lock.get("package", ())}
            for package in lock.get("package", ()):
                for edge in package.get("dependencies", ()):
                    self.assertIn(edge["name"], packages, (strip, way))
            if way != "no-lock" and project.get("dependencies"):
                self.assertTrue(lock, (strip, way))
            self.assertEqual(bool(project.get("dependencies")), "httpx.py" in program.installs, (strip, way))

    def test_a_run_has_only_the_modules_of_the_program(self):
        import sys
        import tempfile
        import types

        import import_runs

        class Unbuilt(import_runs.Runner):
            def _install(self, copy, dist):
                pass

        tools = types.SimpleNamespace(python=sys.executable, run_timeout=20)
        # The entry `installs` came with IMP302: a fixture of another rule may lack it.
        spec = {"roots": None, "builds": True}
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as tmp:
            out = {"runs": {"total": 0}, "errors": []}
            outcome = Unbuilt(root, tools, spec, tmp).run("json", out)
        self.assertEqual((outcome["error"], out["errors"]), (None, []))
        # `site` puts the directories of the installed distributions on `sys.path`.
        self.assertNotIn("site", outcome["loaded"])

    def run_of(self, entry, error=None, where=None, message="", name=None):
        return {"entry": entry, "error": error, "where": where, "message": message, "name": name}

    def test_imp102_confirmed_by_the_failure_at_the_statement(self):
        claim = {"id": "c", "rule": "IMP102", "path": "app/b.py", "line": 5, "entries": ["app.a"]}
        partial = "cannot import name 'helper_a' from partially initialized module 'app.a'"
        result = checkers.check(claim, [self.run_of("app.a", "ImportError", ["app/b.py", 5], partial), self.run_of("app.b")])
        self.assertEqual((result["checked"], result["refutations"]), (1, []))

    def test_imp102_refuted_by_an_import_that_completes_or_fails_elsewhere(self):
        claim = {"id": "c", "rule": "IMP102", "path": "app/b.py", "line": 5, "entries": ["app.a", "app"]}
        partial = "cannot import name 'helper_a' from partially initialized module 'app.a'"
        runs = [self.run_of("app.a"), self.run_of("app", "ImportError", ["app/c.py", 2], partial)]
        result = checkers.check(claim, runs)
        self.assertEqual([f["kind"] for f in result["refutations"]], ["import-completes", "fails-elsewhere"])
        self.assertTrue(result["refutations"][0]["premise"].startswith("Claim: importing `app.a` first completed"))

    def test_imp104_confirmed_by_the_missing_development_module(self):
        claim = {"id": "c", "rule": "IMP104", "module": "app.report", "target": "tests.helpers", "at": ["app/report.py", 1]}
        for name in ("tests", "tests.helpers"):
            run = self.run_of("app.report", "ModuleNotFoundError", ["app/report.py", 1], name=name)
            self.assertEqual(checkers.check(claim, [run])["refutations"], [], name)

    def test_imp104_refuted_by_an_import_that_completes_or_misses_another_module(self):
        claim = {"id": "c", "rule": "IMP104", "module": "app.report", "target": "tests.helpers", "at": ["app/report.py", 1]}
        for run, kind in [
            (self.run_of("app.report"), "import-completes"),
            (self.run_of("app.report", "ModuleNotFoundError", ["app/report.py", 1], name="test"), "fails-elsewhere"),
            (self.run_of("app.report", "ModuleNotFoundError", ["app/other.py", 1], name="tests"), "fails-elsewhere"),
        ]:
            result = checkers.check(claim, [run, self.run_of("app")])
            self.assertEqual((result["checked"], [f["kind"] for f in result["refutations"]]), (1, [kind]))

    def test_imp302_judged_only_by_a_run_that_reaches_the_import(self):
        claim = {"id": "c", "rule": "IMP302", "module": "app", "target": "redis", "at": ["app/cache.py", 2]}
        before = self.run_of("app", "ModuleNotFoundError", ["app/cache.py", 1], name="yaml")
        for run, checked, kinds in [
            (self.run_of("app", "ModuleNotFoundError", ["app/cache.py", 2], name="redis"), 1, []),
            (before, 0, []),
            ({**before, "loaded": ["app", "redis"]}, 1, ["fails-elsewhere"]),
            (self.run_of("app", "ImportError", ["app/cache.py", 2]), 1, ["fails-elsewhere"]),
            (self.run_of("app"), 1, ["import-completes"]),
        ]:
            result = checkers.check(claim, [run])
            self.assertEqual((result["checked"], [f["kind"] for f in result["refutations"]]), (checked, kinds))

    def test_imp201_confirmed_when_importer_loads_forbidden_module(self):
        import import_runs

        spec = {"project_modules": ["app", "app.core", "app.core.models", "app.web", "app.web.views"]}
        # `_claim` distinguishes a concrete submodule claim from an imported-name claim even when
        # both messages use `imports <dotted>` (no `from`).
        mod_claim = import_runs._claim(
            "IMP201",
            {
                "path": "app/core/models.py",
                "line": 1,
                "target": "app.web.views",
                "message": "`<module>` imports `app.web.views` while `app.core.models` loads",
            },
            spec,
        )
        self.assertFalse(mod_claim["is_name"])
        loaded_run = {"entry": "app.core.models", "error": None, "loaded": ["app.core.models", "app.web", "app.web.views"]}
        self.assertEqual(checkers.check(mod_claim, [loaded_run])["refutations"], [])
        # A parent module alone must NOT confirm a concrete submodule claim.
        parent_only = {"entry": "app.core.models", "error": None, "loaded": ["app.core.models", "app.web", "app.web.other"]}
        self.assertEqual([f["kind"] for f in checkers.check(mod_claim, [parent_only])["refutations"]], ["module-not-loaded"])
        # A `from app.web.views import VALUE` name claim is recognized by `_claim` and confirmed
        # when `app.web.views` loads.
        name_claim = import_runs._claim(
            "IMP201",
            {
                "path": "app/core/models.py",
                "line": 1,
                "target": "app.web.views.VALUE",
                "message": "`<module>` imports `app.web.views.VALUE` while `app.core.models` loads",
            },
            spec,
        )
        self.assertTrue(name_claim["is_name"])
        self.assertEqual(checkers.check(name_claim, [loaded_run])["refutations"], [])

    def test_the_claims_of_imp201_at_one_place_are_told_apart_by_their_tier(self):
        import import_runs

        at = {"path": "app/core.py", "line": 1, "column": 8}
        reports = [{**at, "target": "a", "certainty": "exact"}, {**at, "target": "z", "certainty": "heuristic"}]
        dumped = [{**at, "open_premises": []}, {**at, "open_premises": [{"premise": "Module loaded"}]}]
        for order in (reports, reports[::-1]):
            self.assertEqual([r["target"] for r in import_runs.claims_of("IMP201", dumped, order)], ["a"])
        self.assertEqual(import_runs.claims_of("IMP104", dumped, reports[1:]), reports[1:])

    def test_every_report_of_an_import_rule_records_the_stripped_premise(self):
        import driver

        out = {"unrecorded": [], "recorded_checked": 0}
        reports = [
            {"rule": "IMP102", "certainty": "heuristic", "path": "app/b.py", "line": 5, "column": 1, "qualname": "<module>", "open_premises": []},
        ]
        driver._check_open_premises({"rule": "IMP102", "stripped": "Installed names"}, reports, None, out)
        self.assertEqual((out["recorded_checked"], len(out["unrecorded"])), (1, 1))


class Minimizing(unittest.TestCase):
    """A refutation that stands on how the program was built keeps its program text."""

    def test_a_program_is_minimized_with_the_open_premises_it_was_refuted_with(self):
        import argparse

        import minimize
        import run_oracle

        args = argparse.Namespace(heki="heki", python="python", run_timeout=1, open_premises=True)
        args.minimize_per_group, args.minimize_budget = 1, 1
        used = []
        with tempfile.TemporaryDirectory() as args.out:
            folder = os.path.join(args.out, "refutations/x", "seed-1")
            os.makedirs(folder)
            with open(os.path.join(folder, "finding.json"), "w", encoding="utf-8") as f:
                f.write("{}")
            with mock.patch.object(minimize, "minimize", lambda _folder, _finding, tools, *_rest: used.append(tools)):
                run_oracle.minimize_groups({"groups": {"refutations/x": {"seeds": [1]}}}, args)
        self.assertEqual([tools.open_premises for tools in used], [True])

    files = {
        "app/__init__.py": "",
        "app/s0.py": "def f(flag):\n    if flag:\n        return None\n    return 1\n",
    }
    meta = {"entries": [{"module": "app.s0", "func": "f", "inputs": [{"args": [True]}, {"args": [False]}]}]}

    def minimizer(self):
        import minimize

        class Always(minimize.Minimizer):
            def holds(self, files, meta):
                return True

        return Always(None, "EFF101", "x", budget=30)

    def test_a_stripped_premise_keeps_the_program_and_narrows_the_inputs(self):
        finding = {"kind": "stripped-premise", "entry": None, "input": None}
        files, meta = self.minimizer().run(dict(self.files), self.meta, finding)
        self.assertEqual(files, self.files)
        self.assertEqual(meta["entries"][0]["inputs"], [{"args": [True]}])

    def test_a_run_time_refutation_is_reduced(self):
        finding = {"kind": "no-wait", "entry": 0, "input": 1}
        files, _meta = self.minimizer().run(dict(self.files), self.meta, finding)
        self.assertNotEqual(files, self.files)


class Ins:
    """An instruction as `dis` gives it, for the loop matcher."""

    def __init__(self, offset, opname):
        self.offset = offset
        self.opname = opname


class LoopMatching(unittest.TestCase):
    loop = {"id": "L0", "pos": [4, 13, 4, 18], "alt_pos": [[4, 4, 5, 20]]}
    code = [
        Ins(8, "GET_ITER"),
        Ins(10, "FOR_ITER"),
        Ins(14, "UNPACK_SEQUENCE"),
        Ins(16, "STORE_FAST"),
        Ins(18, "STORE_FAST"),
        Ins(20, "LOAD_FAST"),
    ]

    def test_the_iterable_s_position_finds_the_loop(self):
        pos_of = {8: (4, 13, 4, 18), 10: (4, 13, 4, 18), 20: (5, 8, 5, 9)}
        self.assertEqual(monitor.match_loop(self.code, pos_of, self.loop), (8, 10, 20))

    def test_the_statement_s_position_finds_it_on_earlier_cpython_3_12(self):
        pos_of = {8: (4, 4, 5, 20), 10: (4, 4, 5, 20), 20: (5, 8, 5, 9)}
        self.assertEqual(monitor.match_loop(self.code, pos_of, self.loop), (8, 10, 20))

    def test_another_loop_is_not_found(self):
        self.assertIsNone(monitor.match_loop(self.code, {10: (9, 1, 9, 2)}, self.loop))


class Recorder(unittest.TestCase):
    """The recorder on loops of the running interpreter: iterations of a `for` statement, and
    the items of a comprehension whose target and body share one line."""

    SOURCE = (
        "def run(items, rights):\n"
        "    out = []\n"
        "    for x in items:\n"
        "        out.append(x)\n"
        "    for a in items:\n"
        "        out.extend([(a, b) for b in rights if a == b])\n"
        "    return out\n"
    )

    def test_iterations_and_comprehension_items_are_recorded(self):
        import ast
        import importlib
        import tempfile

        import plan

        root = os.path.realpath(tempfile.mkdtemp(prefix="oracle-recorder-"))
        with open(os.path.join(root, "loops_mod.py"), "w", encoding="utf-8") as f:
            f.write(self.SOURCE)
        tree = ast.parse(self.SOURCE)
        fors = [n for n in ast.walk(tree) if isinstance(n, ast.For)]
        comp = next(n for n in ast.walk(tree) if isinstance(n, ast.ListComp))
        loops = [
            plan._loop_entry("Lfor", fors[0], "loops_mod.py"),
            plan._loop_entry(
                "Lcomp", (comp.generators[0], comp), "loops_mod.py", capture_body=["b"], keys=["a", "b"]
            ),
        ]
        recorder = monitor.Recorder(root, {"loops": loops})
        sys.path.insert(0, root)
        try:
            module = importlib.import_module("loops_mod")
            recorder.install()
            recorder.begin_run()
            module.run([1, 2, 3], [2, 5])
            events = recorder.end_run()
        finally:
            recorder.uninstall()
            sys.path.remove(root)
        self.assertEqual(recorder.errors, [])
        plain = [e for e in events if e[0] == "iter" and e[1] == "Lfor"]
        self.assertEqual([e[6] for e in plain], [True, True, True])
        items = [e[8]["b"][2] for e in events if e[0] == "iter" and e[1] == "Lcomp"]
        self.assertEqual(items, [2, 5] * 3)
        keys = [(e[8]["key:a"][0], e[8]["key:b"][0]) for e in events if e[0] == "iter" and e[1] == "Lcomp"]
        self.assertEqual(keys[:2], [(1, 2), (1, 5)])


class RecordedCopies(unittest.TestCase):
    """The plan of a `MUT115` claim and the recorder on a real copy: the change of what the
    copied value holds confirms the claim, a rebinding in the copy refutes it."""

    SOURCE = (
        "def with_base(options, base, rebind):\n"
        "    result = options.copy()\n"
        "    if rebind:\n"
        "        result[\"bases\"] = []\n"
        "    result[\"bases\"].append(base)\n"
        "    result[\"bases\"] += [base]\n"
        "    return result\n"
    )

    def test_a_change_below_the_copy_is_checked_against_the_original(self):
        import importlib
        import tempfile

        import plan

        root = os.path.realpath(tempfile.mkdtemp(prefix="oracle-copies-"))
        with open(os.path.join(root, "copies_mod.py"), "w", encoding="utf-8") as f:
            f.write(self.SOURCE)
        def report(text, line):
            start = self.SOURCE.index(text)
            return {
                "rule_code": "MUT115",
                "certainty": "exact",
                "path": "copies_mod.py",
                "line": line,
                "column": 5,
                "span": {"start": start, "end": self.SOURCE.index("\n", start)},
                "message": "shares",
                "target": "result",
                "related": [{"path": "copies_mod.py", "line": 2, "column": 14, "message": "copy"}],
            }

        planner = plan.build(
            root, [report("result[\"bases\"].append", 5), report("result[\"bases\"] +=", 6)]
        )
        self.assertEqual(len(planner.claims), 2, planner.unmapped)
        claim, augmented = planner.claims
        self.assertEqual(claim["changes"][0]["changed"], 'result["bases"]')
        self.assertEqual(claim["changes"][0]["held"], '(options)["bases"]')
        self.assertEqual(augmented["changes"][0]["kind"], "inplace")
        recorder = monitor.Recorder(root, planner.plan)
        sys.path.insert(0, root)
        try:
            module = importlib.import_module("copies_mod")
            recorder.install()
            runs = []
            for rebind in (False, True):
                recorder.begin_run()
                module.with_base({"bases": ["a"]}, "b", rebind)
                runs.append(run(*recorder.end_run()))
        finally:
            recorder.uninstall()
            sys.path.remove(root)
        self.assertEqual(recorder.errors, [])
        kept = checkers.check(claim, runs[:1])
        self.assertEqual((kept["checked"], kept["refutations"]), (1, []))
        rebound = checkers.check(claim, runs[1:])
        self.assertEqual(rebound["refutations"][0]["kind"], "not-the-copied-object")
        added = checkers.check(augmented, runs[:1])
        self.assertEqual((added["checked"], added["refutations"]), (1, []))


class DeepCopyRecorder(unittest.TestCase):
    """The attributes a line plan names, before and after a real deep copy."""

    SOURCE = (
        "import copy\n"
        "MISSING = object()\n"
        "class Spec:\n"
        "    def __init__(self):\n"
        "        self.value = MISSING\n"
        "def isolated(item):\n"
        "    copied = copy.deepcopy(item)\n"
        "    return copied\n"
    )

    def test_the_original_and_the_copy_hold_different_objects(self):
        import importlib
        import tempfile

        root = os.path.realpath(tempfile.mkdtemp(prefix="oracle-deep-copies-"))
        with open(os.path.join(root, "deep_copies_mod.py"), "w", encoding="utf-8") as f:
            f.write(self.SOURCE)
        attrs = [["item", "value"], ["copied", "value"]]
        recorder = monitor.Recorder(root, {"lines": [{"id": "N0", "path": "deep_copies_mod.py", "line": 7, "attrs": attrs}]})
        sys.path.insert(0, root)
        try:
            module = importlib.import_module("deep_copies_mod")
            recorder.install()
            recorder.begin_run()
            module.isolated(module.Spec())
            events = recorder.end_run()
        finally:
            recorder.uninstall()
            sys.path.remove(root)
        self.assertEqual(recorder.errors, [])
        [event] = [e for e in events if e[0] == "line" and e[1] == "N0"]
        before, after = event[15]["item.value"], event[16]["copied.value"]
        self.assertEqual((before[1][0], before[3], after[3]), ("deep_copies_mod.Spec", "object", "object"))
        self.assertNotEqual(before[2], after[2])
        self.assertIsNone(event[15]["copied.value"])


def _source(text):
    import tempfile

    folder = tempfile.mkdtemp(prefix="oracle-test-")
    os.makedirs(os.path.join(folder, "app"))
    with open(os.path.join(folder, "app", "m.py"), "w", encoding="utf-8") as f:
        f.write(text)
    return Source(folder, "app/m.py")


if __name__ == "__main__":
    unittest.main()
