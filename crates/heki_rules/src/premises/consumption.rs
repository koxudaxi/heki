//! Premises of `MUT106` (`iterator-double-consumption`).

use super::{Closer, OpenCause, Premise};

pub const SINGLE_PASS: Premise = Premise {
    name: "Single-pass",
    states: "both passes go over one iterator, which gives no item after its end: a generator, an iterator that lets go of what it iterates there, or one over builtin containers and other such iterators",
    decided_in: &["heki_rules::mut_rules::iter_consumption::certainty::Certainty::may_give_again"],
};

pub const FULL_FIRST_PASS: Premise = Premise {
    name: "Full first pass",
    states: "the first pass ends only where the iterator does: no `break`, `return`, or `raise` leaves it before, and each call it goes through takes every item",
    decided_in: &["heki_rules::mut_rules::iter_consumption::certainty::Certainty::takes_all"],
};

pub const ON_EVERY_PATH: Premise = Premise {
    name: "On every path",
    states: "every path to the second pass runs the first one to its end, exception edges into handlers included",
    decided_in: &[
        "heki_rules::mut_rules::iter_consumption::certainty::Certainty::always_before",
        "heki_rules::mut_rules::iter_consumption::certainty::Certainty::is_copied",
        "heki_rules::mut_rules::iter_consumption::certainty::Certainty::may_not_repeat",
        "heki_ir::facts::paths::BlockDominators::passes",
    ],
};

pub const NOTHING_ELSE_TAKEN: Premise = Premise {
    name: "Nothing else taken",
    states: "the second pass takes the items of this iterator alone",
    decided_in: &["heki_rules::mut_rules::iter_consumption::certainty::Certainty::takes_all"],
};

pub const MAY_GIVE_ITEMS_AGAIN: OpenCause = OpenCause {
    id: "may-give-items-again",
    premise: &SINGLE_PASS,
    states: "heki does not know that the iterator stays empty after its end: it has only an iterator annotation, it iterates an object of a class heki does not establish to be a builtin container (a file gives its lines again after `seek(0)`), it was made with a `*` argument, a function or a method it calls per item is not known to raise no `StopIteration` (`map`, `filter`, `iter(f, sentinel)`), or it is used in the body of a module, whose names a function may bind again",
    closer: Closer::None,
};

pub const MAY_END_EARLY: OpenCause = OpenCause {
    id: "may-end-early",
    premise: &FULL_FIRST_PASS,
    states: "a call the first pass goes through is not one heki knows to take every item: a function of the project, one that may end before (`{1}.intersection(it)`), one that takes more than the iterator (`heapq.nlargest(n, it)`, `chain(it, rows)`), one calling a function per item that may raise `StopIteration`, or a generator expression over it, which may have been closed",
    closer: Closer::None,
};

pub const NOT_ON_EVERY_PATH: OpenCause = OpenCause {
    id: "not-on-every-path",
    premise: &ON_EVERY_PATH,
    states: "a path reaches the second pass without the end of a full one before it: past a branch, a loop that may run no time, a handler that takes an exception out of the first pass, or a `break`, `return`, `raise`, or a call heki does not know to return that leaves the loop before it repeats the pass, or the second pass is in a `finally` block with several ways into it",
    closer: Closer::Code,
};

pub const TAKES_OTHER_ITEMS: OpenCause = OpenCause {
    id: "takes-other-items",
    premise: &NOTHING_ELSE_TAKEN,
    states: "a call the second pass goes through is not one heki knows to give nothing but the iterator's items: one that takes or adds others (`chain(it, rows)`, `{4}.union(it)`, `sum(it, start=[4])`), a function of the project, or a generator expression over it, which may have begun",
    closer: Closer::None,
};
