//! The clients of network services, databases and model hubs in the ecosystem catalog, end to end:
//! a synchronous call in `async def` and a client or a statement per iteration are reported; the
//! asynchronous twin, a client built once, a call that only builds, and one on a thread are not.
//! Each line of a source that is reported ends with the reports it gets. The libraries are not
//! installed: heki resolves imports by name.

mod common;

use common::Project;
use serde_json::Value;

const RULES: &str = "EFF101,EFF102,EFF103";

/// `(line, reports)` of `source`, checked as `app/service.py`: as its comments say, and as heki
/// reports.
fn reports(name: &str, source: &str) -> [Vec<(u64, String)>; 2] {
    let said = (1..).zip(source.lines()).filter_map(|(line, text)| {
        let (_, codes) = text.split_once("  # EFF")?;
        Some((line, format!("EFF{codes}")))
    });
    let p = Project::new(name);
    p.write("app/service.py", source);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", RULES]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let mut found: Vec<(u64, String)> = Vec::new();
    for report in serde_json::from_str::<Vec<Value>>(&stdout).unwrap() {
        let line = report["line"].as_u64().unwrap();
        let code = common::tiered_code(&report);
        match found.iter_mut().find(|(at, _)| *at == line) {
            Some((_, codes)) => *codes = format!("{codes}, {code}"),
            None => found.push((line, code.to_owned())),
        }
    }
    found.sort();
    [said.collect(), found]
}

const SESSIONS: &str = r#"from sqlalchemy import create_engine
from sqlalchemy.ext.asyncio import AsyncSession, create_async_engine
from sqlalchemy.orm import scoped_session, sessionmaker
from sqlalchemy.orm.session import Session

engine = create_engine("postgresql://")
Bound = sessionmaker(bind=engine)
Later = sessionmaker(expire_on_commit=False)
Threads = scoped_session(sessionmaker())
Classed = sessionmaker(create_async_engine("postgresql+asyncpg://"), class_=AsyncSession)


async def tp_sessions(statement, model, typed: Session):
    with Bound() as session:
        session.execute(statement)  # EFF101
    with Bound.begin() as session:
        session.scalars(statement)  # EFF101
    with Later() as session:
        session.execute(statement)  # EFF101 [heuristic]
        session.query(model).all()  # EFF101
    Threads.execute(statement)  # EFF101 [heuristic]
    Threads().query(model).all()  # EFF101
    typed.execute(statement)  # EFF101


async def tn_sessions(statement, model):
    async with Classed() as session:
        waiting = session.execute(statement)
        await waiting
    Bound().query(model).filter()


def tp_statement_per_item(statements):
    session = Bound()
    later = Later()
    for statement in statements:
        session.execute(statement)  # EFF103
        later.execute(statement)  # EFF103 [heuristic]
"#;

/// The sessions of a `sessionmaker` are synchronous for certain when it is bound to an `Engine`,
/// which an `AsyncSession` refuses, and untyped when it is given their class.
#[test]
fn a_session_maker_tells_the_class_of_its_sessions() {
    let [said, found] = reports("client_libraries_sessions", SESSIONS);
    assert_eq!(found, said);
}
