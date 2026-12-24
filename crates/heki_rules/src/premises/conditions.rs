//! The conditions of an exact tier that are no premises of the claim: the claim holds whatever
//! they say, and a report is exact only where its change pays off.

use super::{
    Closer, FIXED_BY_THE_CODE, ITEMS_NOT_FROM_THE_DATA, LIBRARY_CALL_WITHOUT_ITEMS,
    NO_ITEMS_FOLLOWED, OpenCause,
};
use heki_diagnostics::{Axis, OpenCondition, OpenRecord, RelatedLocation};
use serde::Serialize;

/// A condition of an exact rule's exact tier that is no premise of its claim: the claim is true
/// whatever it says (the rule pages say so under "Not part of the claim"), and a report is exact
/// only when it holds because the change then pays off (Safety × Profitability).
/// The premise rows, the claims, and the oracle's strips do not list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Condition {
    pub name: &'static str,
    pub axis: Axis,
    pub states: &'static str,
    /// Where heki decides it, as [`Premise::decided_in`].
    pub decided_in: &'static [&'static str],
}

pub const TRIP_COUNT_OPEN: Condition = Condition {
    name: "Trip count open",
    axis: Axis::Profitability,
    states: "the data decides the number of times the loop runs, so the cost grows with it: the loop steps through items the data decides, as \"Origin\" establishes them (a parameter, the rows of a query, the lines of a file, the entries of a directory), and the code does not fix or cap their number",
    decided_in: &[
        "heki_ir::facts::FnIndex::fixed_trips",
        "heki_rules::eff_rules::DataOrigins::of_loop_items",
    ],
};

/// Why a report left a [`Condition`] open, from a closed list kept next to the condition, as
/// [`OpenCause`] is for a premise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ConditionCause {
    /// Unique within its condition, kebab-case.
    pub id: &'static str,
    pub condition: &'static Condition,
    pub states: &'static str,
    pub closer: Closer,
}

pub const TRIP_COUNT_FIXED: ConditionCause = ConditionCause {
    id: "trip-count-fixed",
    condition: &TRIP_COUNT_OPEN,
    states: "the code fixes or caps the loop's trip count (`range` of constants, a display, a slice, a length test, a counter): the change pays off only for a loop the data sizes",
    closer: Closer::None,
};

pub const TRIPS_FIXED_BY_THE_CODE: ConditionCause = ConditionCause {
    id: FIXED_BY_THE_CODE.id,
    condition: &TRIP_COUNT_OPEN,
    states: "some of the loop's items are ones the code fixes (a literal, a display, a module constant, `range` of constants), although it does not fix their number",
    closer: FIXED_BY_THE_CODE.closer,
};

pub const TRIPS_NOT_FROM_THE_DATA: ConditionCause = ConditionCause {
    id: ITEMS_NOT_FROM_THE_DATA.id,
    condition: &TRIP_COUNT_OPEN,
    states: "the loop's items come from something heki does not take as the data: a method's receiver (`self.layers`), a project function's result whose returns heki does not follow to such items, or a call heki does not resolve, so the program's structure may decide their number",
    closer: ITEMS_NOT_FROM_THE_DATA.closer,
};

pub const TRIPS_FROM_A_CALL_WITHOUT_ITEMS: ConditionCause = ConditionCause {
    id: LIBRARY_CALL_WITHOUT_ITEMS.id,
    condition: &TRIP_COUNT_OPEN,
    states: "the loop's items are a library call's result whose catalog entry does not say that the data decides their number (`items`)",
    closer: LIBRARY_CALL_WITHOUT_ITEMS.closer,
};

pub const TRIPS_WITHOUT_ITEMS_FOLLOWED: ConditionCause = ConditionCause {
    id: NO_ITEMS_FOLLOWED.id,
    condition: &TRIP_COUNT_OPEN,
    states: "heki follows no items the loop steps through: a `while` loop, `range` of a number that is no constant or length, or an iterable the walk does not decide",
    closer: NO_ITEMS_FOLLOWED.closer,
};

/// The causes of "Trip count open" for a loop whose items "Origin" does not establish as the
/// data's: one for each cause of "Origin", with its id and closer ([`trip_count_cause`]).
pub(super) const TRIP_COUNT_ORIGIN_CAUSES: &[&ConditionCause] = &[
    &TRIPS_FIXED_BY_THE_CODE,
    &TRIPS_NOT_FROM_THE_DATA,
    &TRIPS_FROM_A_CALL_WITHOUT_ITEMS,
    &TRIPS_WITHOUT_ITEMS_FOLLOWED,
];

pub const ROUND_TRIP_PER_ITEM: Condition = Condition {
    name: "Round trip per item",
    axis: Axis::Profitability,
    states: "the data decides the number of times the loop runs, as \"Trip count open\" says, or the loop is a `for` loop or a comprehension over items heki does not follow, the code does not fix their number, each stands for one item of the data, and the statement goes to a database outside the process",
    decided_in: &[
        "heki_ir::facts::FnIndex::fixed_trips",
        "heki_rules::eff_rules::DataOrigins::of_loop_items",
        "heki_rules::eff_rules::round_trips::left_out",
    ],
};

pub const ROUND_TRIPS_FIXED: ConditionCause = ConditionCause {
    id: FIXED_BY_THE_CODE.id,
    condition: &ROUND_TRIP_PER_ITEM,
    states: "the code fixes the loop's items or bounds their number (a literal, a display, a constant, an enumeration, `range` of constants, a slice, a length test, a counter), or the loop retries or polls",
    closer: Closer::None,
};

pub const WHILE_LOOP: ConditionCause = ConditionCause {
    id: "while-loop",
    condition: &ROUND_TRIP_PER_ITEM,
    states: "a `while` loop steps through no items one statement could ask for together: it often reads page by page or drains a queue",
    closer: Closer::None,
};

pub const BATCHES: ConditionCause = ConditionCause {
    id: "batches",
    condition: &ROUND_TRIP_PER_ITEM,
    states: "each item of the loop stands for many items of the data (a `range` with a step, `itertools.batched`, a project function giving such batches), so each statement can already ask for many",
    closer: Closer::None,
};

pub const DATABASE_IN_THE_PROCESS: ConditionCause = ConditionCause {
    id: "database-in-the-process",
    condition: &ROUND_TRIP_PER_ITEM,
    states: "the statement goes to `sqlite3` or `duckdb`, which run in the process, so it costs no round trip",
    closer: Closer::None,
};

/// Every cause of a condition, once.
pub const CONDITION_CAUSES: &[&ConditionCause] = &[
    &ROUND_TRIPS_FIXED,
    &WHILE_LOOP,
    &BATCHES,
    &DATABASE_IN_THE_PROCESS,
    &TRIP_COUNT_FIXED,
    &TRIPS_FIXED_BY_THE_CODE,
    &TRIPS_NOT_FROM_THE_DATA,
    &TRIPS_FROM_A_CALL_WITHOUT_ITEMS,
    &TRIPS_WITHOUT_ITEMS_FOLLOWED,
];

/// The cause of "Trip count open" for a loop whose items are not the data's, `origin` being the
/// cause of "Origin" that says why ([`TRIP_COUNT_ORIGIN_CAUSES`]).
pub fn trip_count_cause(origin: &OpenCause) -> &'static ConditionCause {
    TRIP_COUNT_ORIGIN_CAUSES
        .iter()
        .copied()
        .find(|c| c.id == origin.id)
        .unwrap_or(&TRIPS_NOT_FROM_THE_DATA)
}

impl ConditionCause {
    /// The record of this cause on a report: where the condition is open, and what the
    /// statement leaves out.
    pub fn open_at(
        &'static self,
        at: Option<RelatedLocation>,
        detail: Option<String>,
    ) -> OpenRecord {
        OpenRecord::Condition(OpenCondition {
            axis: self.condition.axis,
            condition: self.condition.name,
            cause: self.id,
            at,
            detail,
        })
    }
}

/// The cause `id` of the condition named `condition`.
pub fn condition_cause(condition: &str, id: &str) -> Option<&'static ConditionCause> {
    CONDITION_CAUSES
        .iter()
        .copied()
        .find(|c| c.condition.name == condition && c.id == id)
}
