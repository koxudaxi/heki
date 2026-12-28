//! Mirror of the rows of client libraries, verified against `kb/ecosystem/`: what a call of each
//! class does, and the classes whose rows repeat those of another class.

use super::*;

const NONE: &[ExecEffectKind] = &[];
const CLIENT: &[ExecEffectKind] = &[UnpooledClientAlloc];

/// The clients of `httpx`, whose pool an LLM client built over one uses.
pub(crate) const HTTP_CLIENTS: &[&str] = &[
    "httpx.Client",
    "httpx.Client(local transport)",
    "httpx.Client(other transport)",
    "httpx.AsyncClient",
];

/// What a call does, and the calls that do it: the classes and modules they are members of, a
/// colon, and their names.
fn calls() -> Vec<(EcosystemEntry, &'static [&'static str])> {
    vec![]
}

/// The rows of the client libraries, and those of the classes a call's arguments tell apart: each
/// is a class of the catalog whose methods are the library's (`api`).
pub(crate) fn client_libraries() -> Vec<(Vec<String>, EcosystemEntry)> {
    let symbols = |line: &'static str| {
        let (owners, names) = line.split_once(": ").unwrap();
        let words = |text: &'static str| Vec::from_iter(text.split_whitespace());
        with_prefix_all(&words(owners), &words(names))
    };
    (calls().into_iter())
        .map(|(facts, lines)| (lines.iter().copied().flat_map(symbols).collect(), facts))
        .chain(session_makers())
        .chain([(
            s(&["redis.StrictRedis"]),
            with_cases(strict_redis(), entry(CLIENT)),
        )])
        .collect()
}

fn method_of(
    library: &str,
    class: &str,
    name: &str,
    e: EcosystemEntry,
) -> (Vec<String>, EcosystemEntry) {
    let api = Some(format!("{library}.{name}"));
    (vec![format!("{class}.{name}")], EcosystemEntry { api, ..e })
}

const SESSION: &str = "sqlalchemy.orm.Session";
const SESSION_OF_ANY_CLASS: &str = "sqlalchemy.orm.Session(any class)";

/// The makers of sessions: bound to a synchronous engine, and those whose sessions may be of any
/// class; and the registry that holds one.
fn session_makers() -> Vec<(Vec<String>, EcosystemEntry)> {
    let library = "sqlalchemy.orm.sessionmaker";
    let any = returning("sqlalchemy.orm.sessionmaker(any class)", entry(NONE));
    let held = "sqlalchemy.orm.scoped_session";
    let mut rows = vec![
        (s(&[library]), with_cases(session_classes(), any)),
        (s(&[held]), returning(held, entry(NONE))),
        (
            vec![format!("{held}.__call__")],
            returning(SESSION_OF_ANY_CLASS, entry(NONE)),
        ),
    ];
    for (class, session) in [
        ("sqlalchemy.orm.sessionmaker(engine)", SESSION),
        (
            "sqlalchemy.orm.sessionmaker(any class)",
            SESSION_OF_ANY_CLASS,
        ),
    ] {
        let made = returning(session, entry(NONE));
        rows.push(method_of(library, class, "__call__", made.clone()));
        let begun = EcosystemEntry {
            sync_lock_or_tx: true,
            ..made
        };
        rows.push(method_of(library, class, "begin", begun));
    }
    rows
}

/// A maker keeps its sessions untyped when it is given their class.
fn session_classes() -> Vec<ArgCase> {
    let given = |arg, param: &str, class: &str, test| ArgCase {
        arg: Some(arg),
        param: Some(param.to_owned()),
        return_type: Some(class.to_owned()),
        ..test
    };
    let engine = ArgCase {
        instance_of: s(&["sqlalchemy.engine.Engine", "sqlalchemy.engine.Connection"]),
        ..ArgCase::default()
    };
    let any = ArgCase {
        passed: true,
        ..ArgCase::default()
    };
    vec![
        given(1, "class_", "sqlalchemy.orm.sessionmaker", any),
        given(0, "bind", "sqlalchemy.orm.sessionmaker(engine)", engine),
    ]
}

/// The arguments of `redis.StrictRedis(...)` that tell the call gives a `redis.Redis`.
fn strict_redis() -> Vec<ArgCase> {
    let given = |arg, param: &str| ArgCase {
        arg,
        param: Some(param.to_owned()),
        passed: true,
        return_type: Some("redis.Redis".to_owned()),
        ..ArgCase::default()
    };
    let by_position = [
        (0, "host"),
        (1, "port"),
        (2, "db"),
        (3, "password"),
        (8, "connection_pool"),
    ];
    let by_name = [
        "unix_socket_path",
        "decode_responses",
        "username",
        "ssl",
        "socket_timeout",
    ];
    (by_position
        .iter()
        .map(|&(arg, param)| given(Some(arg), param)))
    .chain(by_name.iter().map(|param| given(None, param)))
    .collect()
}

/// The classes with the rows of `sqlalchemy.orm.Session`: whether heki knows that a session is no
/// `AsyncSession`, and whether the class is one of the catalog.
const SESSIONS: [(&str, bool, bool); 3] = [
    ("sqlalchemy.orm.session.Session", true, true),
    (SESSION_OF_ANY_CLASS, false, true),
    ("sqlalchemy.orm.scoped_session", false, false),
];

/// The rows that repeat those of another class: `SESSIONS` have the methods of a `Session`.
pub(crate) fn repeated(rows: &BTreeMap<String, EcosystemEntry>) -> Vec<EcosystemEntry> {
    let under = |prefix: &'static str| {
        (rows.iter()).filter_map(move |(symbol, row)| Some((symbol.strip_prefix(prefix)?, row)))
    };
    SESSIONS
        .iter()
        .flat_map(|&(class, synchronous, api)| {
            under("sqlalchemy.orm.Session.").map(move |(method, row)| {
                let waits = row.effects.contains(&BlockingDb) && row.emits == Emits::Always;
                EcosystemEntry {
                    symbol: format!("{class}.{method}"),
                    api: api.then(|| row.symbol.clone()),
                    emits: match waits && !synchronous {
                        true => Emits::UnlessConfiguredOtherwise,
                        false => row.emits,
                    },
                    ..row.clone()
                }
            })
        })
        .collect()
}
