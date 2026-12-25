"""A database and a clock for the tests: every test starts empty, on the same Monday."""

from __future__ import annotations

import urllib.request
from collections.abc import Iterator
from datetime import UTC, datetime
from typing import Any

import pytest
from sqlalchemy import Connection, Engine, event
from sqlalchemy.orm import Session, sessionmaker

from depot.core import clock
from depot.core.context import AppContext
from depot.core.db import make_engine
from depot.models.registry import full_metadata
from tests.builders import Builder
from tests.events import EventSystem


@pytest.fixture(autouse=True)
def monday_morning(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(clock, "now", lambda: datetime(2026, 3, 2, 8, 30, tzinfo=UTC))


@pytest.fixture(autouse=True)
def events(monkeypatch: pytest.MonkeyPatch) -> EventSystem:
    system = EventSystem()
    monkeypatch.setattr(urllib.request, "_opener", system)
    return system


@pytest.fixture(scope="session")
def engine() -> Engine:
    engine = make_engine()

    # The driver begins transactions too late for savepoints, so SQLAlchemy begins them.
    @event.listens_for(engine, "connect")
    def _no_transactions_of_the_driver(connection: Any, record: object) -> None:
        connection.isolation_level = None

    @event.listens_for(engine, "begin")
    def _begin(connection: Connection) -> None:
        connection.exec_driver_sql("BEGIN")

    full_metadata().create_all(engine)
    return engine


@pytest.fixture
def sessions(engine: Engine) -> Iterator[sessionmaker[Session]]:
    with engine.connect() as connection:
        transaction = connection.begin()
        yield sessionmaker(
            connection, expire_on_commit=False, join_transaction_mode="create_savepoint"
        )
        transaction.rollback()


@pytest.fixture
def session(sessions: sessionmaker[Session]) -> Iterator[Session]:
    with sessions() as session:
        yield session


@pytest.fixture
def build(session: Session) -> Builder:
    return Builder(session)


@pytest.fixture
def context(sessions: sessionmaker[Session]) -> AppContext:
    return AppContext(sessions)
