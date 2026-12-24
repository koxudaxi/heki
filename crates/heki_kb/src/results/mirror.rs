//! Mirror of the rows that name the object a library call finds or makes, verified against
//! `kb/ecosystem/`: what each gives, and the calls between the statement and that object.

use crate::{ArgCase, ArgLiteral, EcosystemEntry};

const SELECT: &str = "sqlalchemy.sql.Select";
const SCALAR_SELECT: &str = "sqlmodel.sql.expression.SelectOfScalar";
const RESULT: &str = "sqlalchemy.engine.Result";
const SCALARS: &str = "sqlalchemy.engine.ScalarResult";
const QUERY: &str = "sqlalchemy.orm.Query";

const QUERYSET: &str = "django.db.models.query.QuerySet";
const MANAGER: &str = "django.db.models.Manager";

const SESSIONS: &[&str] = &[
    "sqlalchemy.orm.Session",
    "sqlalchemy.ext.asyncio.AsyncSession",
    "sqlmodel.Session",
    "sqlmodel.ext.asyncio.session.AsyncSession",
];

const QUERY_CHANGES_COLUMNS: &[&str] = &[
    "with_entities",
    "add_columns",
    "union",
    "union_all",
    "from_statement",
];

const SELECT_BUILDERS: &[&str] = &[
    "add_columns",
    "add_cte",
    "correlate",
    "correlate_except",
    "distinct",
    "execution_options",
    "fetch",
    "filter",
    "filter_by",
    "group_by",
    "having",
    "join",
    "join_from",
    "limit",
    "offset",
    "options",
    "order_by",
    "outerjoin",
    "outerjoin_from",
    "params",
    "prefix_with",
    "select_from",
    "slice",
    "suffix_with",
    "where",
    "with_for_update",
    "with_hint",
    "with_statement_hint",
];

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn members(class: &str, methods: &[&str]) -> Vec<String> {
    methods.iter().map(|m| format!("{class}.{m}")).collect()
}

fn returning(text: &str) -> EcosystemEntry {
    EcosystemEntry {
        return_type: Some(text.to_owned()),
        opaque_to_layer3: true,
        ..EcosystemEntry::default()
    }
}

/// One more column than the first leaves `class` no argument.
fn of_one_entity(class: &str) -> EcosystemEntry {
    EcosystemEntry {
        cases: vec![ArgCase {
            arg: Some(1),
            passed: true,
            return_type: Some(class.to_owned()),
            ..ArgCase::default()
        }],
        ..returning(&format!("{class}[$0()]"))
    }
}

/// The rows the catalog holds for these results alone.
pub(crate) fn rows() -> Vec<(Vec<String>, EcosystemEntry)> {
    let of = |class: &str| format!("{class}[~0]");
    let holding = |class: &str| {
        let row = EcosystemEntry {
            item_type: Some("~0".to_owned()),
            opaque_to_layer3: true,
            ..EcosystemEntry::default()
        };
        (names(&[class]), row)
    };
    let selects = [
        "sqlalchemy.select",
        "sqlalchemy.future.select",
        "sqlalchemy.sql.select",
        "sqlalchemy.sql.expression.select",
    ];
    let of_scalar = EcosystemEntry {
        cases: of_one_entity(SELECT).cases,
        ..returning(&format!("{SCALAR_SELECT}[$0()]"))
    };
    let first_column = format!("{SCALARS}[*~0]");
    let index = |class: &str| ArgCase {
        arg: Some(0),
        param: Some("index".to_owned()),
        return_type: Some(class.to_owned()),
        ..ArgCase::default()
    };
    let of_index = EcosystemEntry {
        cases: vec![
            ArgCase {
                equals: Some(ArgLiteral::Int(0)),
                ..index(&first_column)
            },
            ArgCase {
                passed: true,
                ..index(SCALARS)
            },
        ],
        ..returning(&first_column)
    };
    let found = ["scalar", "scalar_one", "scalar_one_or_none"];
    let builders = |class| members(class, SELECT_BUILDERS);
    vec![
        (names(&selects), of_one_entity(SELECT)),
        (builders(SELECT), returning(&of(SELECT))),
        (
            [SELECT, SCALAR_SELECT]
                .map(|class| format!("{class}.with_only_columns"))
                .to_vec(),
            returning(SELECT),
        ),
        (
            names(&["sqlmodel.select", "sqlmodel.sql.expression.select"]),
            of_scalar,
        ),
        (builders(SCALAR_SELECT), returning(&of(SCALAR_SELECT))),
        (members(RESULT, &found), returning("*~0")),
        (members(RESULT, &["scalars"]), of_index),
        (
            members(RESULT, &["unique", "yield_per"]),
            returning(&of(RESULT)),
        ),
        (
            members(SCALARS, &["first", "one", "one_or_none"]),
            returning("~0"),
        ),
        (
            members(SCALARS, &["all", "fetchall", "fetchmany"]),
            returning("builtins.list[~0]"),
        ),
        (
            members(SCALARS, &["unique", "yield_per"]),
            returning(&of(SCALARS)),
        ),
        holding(SCALARS),
        holding(QUERY),
        (names(&["sqlmodel.Session.query"]), of_one_entity(QUERY)),
        (
            names(&["contextlib.closing"]),
            EcosystemEntry {
                params: names(&["thing"]),
                ..returning("contextlib.closing[$thing]")
            },
        ),
    ]
}

/// `row`, a row that says more than its result, with what the call it stands for gives.
pub(crate) fn typed(row: EcosystemEntry) -> EcosystemEntry {
    let (class, method) = row.symbol.rsplit_once('.').unwrap_or_default();
    let later = |text: &str| format!("typing.Awaitable[{text}]");
    let of_session = |text: &str| match class.ends_with(".AsyncSession") {
        true => later(text),
        false => text.to_owned(),
    };
    let typed = match (class, method) {
        (_, "get" | "get_one") if SESSIONS.contains(&class) => EcosystemEntry {
            params: names(&["entity", "ident"]),
            ..returning(&of_session("$entity()"))
        },
        (_, "scalar" | "scalars" | "execute" | "exec") if SESSIONS.contains(&class) => {
            let result = match method {
                "scalar" => Some(of_session("*$statement~0")),
                "scalars" => Some(of_session(&format!("{SCALARS}[*$statement~0]"))),
                "execute" => Some(of_session(&format!("{RESULT}[$statement~0]"))),
                _ => None,
            };
            let of_scalars = ArgCase {
                arg: Some(0),
                param: Some("statement".to_owned()),
                instance_of: names(&[SCALAR_SELECT]),
                return_type: Some(of_session(&format!("{SCALARS}[$statement~0]"))),
                ..ArgCase::default()
            };
            EcosystemEntry {
                params: names(&["statement", "params"]),
                cases: Vec::from_iter(result.is_none().then_some(of_scalars)),
                return_type: result,
                ..EcosystemEntry::default()
            }
        }
        ("sqlalchemy.orm.Session", "query") => of_one_entity(QUERY),
        (QUERY, "first" | "one" | "one_or_none" | "scalar" | "get") => returning("~0"),
        (QUERY, "all") => returning("builtins.list[~0]"),
        (QUERY, _) if row.return_type.is_some() && !QUERY_CHANGES_COLUMNS.contains(&method) => {
            returning(&format!("{QUERY}[~0]"))
        }
        (QUERYSET | MANAGER, "filter" | "exclude" | "all" | "order_by") => {
            returning(&format!("{QUERYSET}[~0]"))
        }
        (QUERYSET | MANAGER, "get" | "first" | "last" | "create") => returning("~0"),
        (QUERYSET | MANAGER, "aget" | "afirst" | "alast" | "acreate") => returning(&later("~0")),
        ("django.db.models.query", "QuerySet") => EcosystemEntry {
            item_type: Some("~0".to_owned()),
            ..row.clone()
        },
        _ => return row,
    };
    EcosystemEntry {
        item_type: typed.item_type,
        return_type: typed.return_type,
        params: typed.params,
        cases: typed.cases,
        ..row
    }
}
