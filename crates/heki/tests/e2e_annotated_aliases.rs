//! Types written through `Annotated[T, ...]` whose metadata is a call (`Depends(get_session)`,
//! `Field(max_length=3)`): an alias of one names `T` as the annotation written directly does,
//! by plain assignment, `TypeAlias`, a `type` statement, nested, under another name of
//! `Annotated`, imported from another module, and with `Optional` or `| None` around it. A list
//! a validator in such metadata may cap keeps its loops heuristic.

mod common;

use common::Project;
use serde_json::Value;

/// `(file:line, rule)` of every diagnostic `heki check --select EFF103` reports, sorted.
fn reported(p: &Project) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF103"]);
    assert!(code == 0 || code == 1, "exit {code}: {stderr}");
    let diags: Vec<Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"));
    let mut out: Vec<(String, String)> = diags
        .iter()
        .map(|d| {
            (
                format!("{}:{}", d["path"].as_str().unwrap(), d["line"]),
                common::tiered_code(d).to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = expected
        .iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect();
    out.sort();
    out
}

const DEPS: &str = r#"from __future__ import annotations

from collections.abc import Generator
from typing import Annotated

from fastapi import Depends
from sqlalchemy.orm import Session


def _get_session() -> Generator[Session, None, None]: ...


SessionDep = Annotated[Session, Depends(_get_session, scope="function")]
"#;

const BODIES: &str = r#"from pydantic import BaseModel


class Entry(BaseModel):
    key: str
    value: str


class UpdateAction(BaseModel):
    entities: list[Entry]
"#;

/// A bulk update that loads each row through a helper whose session parameter is annotated
/// with the alias: one query per item.
const ONE_QUERY_PER_ITEM: &str = r#"from __future__ import annotations

from sqlalchemy import select
from sqlalchemy.orm import Session

from bodies import Entry, UpdateAction
from deps import SessionDep


class Row:
    key: str
    value: str


def update_one(key: str, body: Entry, session: SessionDep) -> Row:
    old = session.scalar(select(Row).filter_by(key=key).limit(1))
    if not old:
        raise KeyError(key)
    old.value = body.value
    return old


class EntryService:
    def __init__(self, session: Session) -> None:
        self.session = session

    def update_all(self, action: UpdateAction, done: list[str]) -> None:
        for entity in action.entities:
            updated = update_one(entity.key, entity, self.session)
            done.append(updated.key)

    def update_found(self, action: UpdateAction, found: set[str], done: list[str]) -> None:
        for entity in action.entities:
            if entity.key not in found:
                continue
            updated = update_one(entity.key, entity, self.session)
            done.append(updated.key)
"#;

/// The same update after the fix: one query loads every row, and the helper takes the row.
const ONE_QUERY_FOR_ALL: &str = r#"from __future__ import annotations

from sqlalchemy import select
from sqlalchemy.orm import Session

from bodies import Entry, UpdateAction
from deps import SessionDep


class Row:
    key: str
    value: str


def update_one(old: Row, body: Entry) -> Row:
    old.value = body.value
    return old


def load(keys: set[str], session: SessionDep) -> dict[str, Row]:
    rows = session.scalars(select(Row).where(Row.key.in_(keys)))
    return {row.key: row for row in rows}


class EntryService:
    def __init__(self, session: Session) -> None:
        self.session = session

    def update_all(self, action: UpdateAction, done: list[str]) -> None:
        existing = load({entity.key for entity in action.entities}, self.session)
        for entity in action.entities:
            if entity.key not in existing:
                continue
            updated = update_one(existing[entity.key], entity)
            done.append(updated.key)
"#;

#[test]
fn a_query_per_item_through_an_annotated_alias_is_reported_and_its_fix_is_not() {
    let p = Project::new("annotated_alias_bulk_update");
    p.write("deps.py", DEPS)
        .write("bodies.py", BODIES)
        .write("service.py", ONE_QUERY_PER_ITEM);
    // The skipped items leave the premise "every iteration" open in `update_found`.
    assert_eq!(
        reported(&p),
        pairs(&[
            ("service.py:29", "EFF103"),
            ("service.py:36", "EFF103 [heuristic]"),
        ])
    );
    p.write("service.py", ONE_QUERY_FOR_ALL);
    assert_eq!(reported(&p), pairs(&[]));
}

/// A module whose `run` sends one query per key through a session annotated `{annotation}`,
/// after the definitions `{defs}`.
fn session_module(defs: &str, annotation: &str) -> String {
    format!(
        r#"import typing
from typing import Annotated, Optional, TypeAlias
from typing import Annotated as A

from fastapi import Depends
from sqlalchemy import select
from sqlalchemy.orm import Session


class Row:
    key: str


def get(): ...


{defs}


def run(session: {annotation}, keys: list[str]) -> None:
    for key in keys:
        session.scalar(select(Row).filter_by(key=key))
"#
    )
}

#[test]
fn every_way_to_name_an_annotated_type_with_call_metadata_names_its_type() {
    let cases: &[(&str, &str, &str)] = &[
        ("direct", "", "Annotated[Session, Depends(get)]"),
        (
            "plain",
            "SessionDep = Annotated[Session, Depends(get)]",
            "SessionDep",
        ),
        (
            "type_alias",
            "SessionDep: TypeAlias = Annotated[Session, Depends(get)]",
            "SessionDep",
        ),
        (
            "type_statement",
            "type SessionDep = Annotated[Session, Depends(get)]",
            "SessionDep",
        ),
        (
            "nested",
            "Inner = Annotated[Session, Depends(get)]; SessionDep = Annotated[Inner, Depends(get)]",
            "SessionDep",
        ),
        (
            "nested_in_one",
            "SessionDep = Annotated[Annotated[Session, Depends(get)], Depends(get)]",
            "SessionDep",
        ),
        (
            "attribute",
            "SessionDep = typing.Annotated[Session, Depends(get)]",
            "SessionDep",
        ),
        (
            "renamed",
            "SessionDep = A[Session, Depends(get)]",
            "SessionDep",
        ),
        (
            "optional_around",
            "SessionDep = Annotated[Session, Depends(get)]",
            "Optional[SessionDep]",
        ),
        (
            "none_around",
            "SessionDep = Annotated[Session, Depends(get)]",
            "SessionDep | None",
        ),
        (
            "optional_inside",
            "SessionDep = Annotated[Optional[Session], Depends(get)]",
            "SessionDep",
        ),
    ];
    for (name, defs, annotation) in cases {
        let p = Project::new(&format!("annotated_alias_{name}"));
        p.write("app.py", &session_module(defs, annotation));
        assert_eq!(
            reported(&p),
            pairs(&[("app.py:22", "EFF103")]),
            "{name}: {annotation}"
        );
    }
    // Imported from the module that defines it, by assignment or by a `type` statement.
    for (name, defs) in [
        ("imported", "SessionDep = Annotated[Session, Depends(get)]"),
        (
            "imported_type_statement",
            "type SessionDep = Annotated[Session, Depends(get)]",
        ),
    ] {
        let p = Project::new(&format!("annotated_alias_{name}"));
        p.write("deps.py", &session_module(defs, "Session")).write(
            "app.py",
            &session_module("from deps import SessionDep", "SessionDep"),
        );
        assert_eq!(
            reported(&p),
            pairs(&[("app.py:22", "EFF103"), ("deps.py:22", "EFF103")]),
            "{name}"
        );
    }
    // A subscript of another class with a call in it names no type.
    let p = Project::new("annotated_alias_other_subscript");
    p.write(
        "app.py",
        &session_module("SessionDep = Dict[Session, Depends(get)]", "SessionDep"),
    );
    assert_eq!(reported(&p), pairs(&[]));
    let p = Project::new("annotated_alias_subscript_head");
    p.write(
        "app.py",
        &session_module(
            "SessionDep = Dict[int][Session, Depends(get)]",
            "SessionDep",
        ),
    );
    assert_eq!(reported(&p), pairs(&[]));
}

/// A module whose pydantic model `Body` has the field `tags: {annotation}` after the
/// definitions `{defs}`, and a loop sending one query per tag.
fn tags_module(defs: &str, annotation: &str) -> String {
    format!(
        r#"from typing import Annotated, Optional, TypeAlias

from pydantic import BaseModel, Field
from sqlalchemy import select
from sqlalchemy.orm import Session


class Row:
    key: str


{defs}


class Body(BaseModel):
    tags: {annotation}


def run(session: Session, body: Body) -> None:
    for key in body.tags:
        session.scalar(select(Row).filter_by(key=key))
"#
    )
}

type Case<'a> = (&'a str, &'a str, &'a str, &'a [(String, String)]);

#[test]
fn a_cap_in_annotated_metadata_keeps_a_loop_over_the_field_heuristic() {
    const TAGS: &str = "Tags = Annotated[list[str], Field(max_length=3)]";
    let heuristic = pairs(&[("app.py:21", "EFF103 [heuristic]")]);
    let exact = pairs(&[("app.py:21", "EFF103")]);
    // (case, alias definition, annotation of the field, expected reports)
    let cases: &[Case] = &[
        (
            "direct",
            "",
            "Annotated[list[str], Field(max_length=3)]",
            &heuristic,
        ),
        ("plain", TAGS, "Tags", &heuristic),
        (
            "type_alias",
            "Tags: TypeAlias = Annotated[list[str], Field(max_length=3)]",
            "Tags",
            &heuristic,
        ),
        (
            "type_statement",
            "type Tags = Annotated[list[str], Field(max_length=3)]",
            "Tags",
            &heuristic,
        ),
        ("optional_around", TAGS, "Optional[Tags]", &heuristic),
        ("none_around", TAGS, "Tags | None", &heuristic),
        (
            "nested",
            "Tags = Annotated[Annotated[list[str], Field(max_length=3)], \"doc\"]",
            "Tags",
            &heuristic,
        ),
        // A string is no validator.
        (
            "string_metadata",
            "Tags = Annotated[list[str], \"doc\"]",
            "Tags",
            &exact,
        ),
    ];
    for (name, defs, annotation, expected) in cases {
        let p = Project::new(&format!("annotated_cap_{name}"));
        p.write("app.py", &tags_module(defs, annotation));
        assert_eq!(reported(&p), *expected, "{name}: {annotation}");
    }
    for (name, defs) in [
        ("imported", TAGS),
        (
            "imported_type_statement",
            "type Tags = Annotated[list[str], Field(max_length=3)]",
        ),
    ] {
        let p = Project::new(&format!("annotated_cap_{name}"));
        p.write(
            "deps.py",
            &format!("from typing import Annotated\n\nfrom pydantic import Field\n\n{defs}\n"),
        )
        .write("app.py", &tags_module("from deps import Tags", "Tags"));
        assert_eq!(reported(&p), heuristic, "{name}");
    }
}
