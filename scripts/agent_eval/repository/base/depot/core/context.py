"""What a request handler and a job are given."""

from __future__ import annotations

from dataclasses import dataclass, field

from sqlalchemy.orm import Session, sessionmaker

from depot.core.db import UnitOfWork


@dataclass(frozen=True, slots=True)
class Settings:
    """The settings of an installation."""

    carrier_url: str = "https://timetable.carriers.example"
    currency: str = "EUR"
    home_country: str = "DE"
    page_size: int = 50


@dataclass(frozen=True, slots=True)
class AppContext:
    """The settings and the way to the database."""

    sessions: sessionmaker[Session]
    settings: Settings = field(default_factory=Settings)

    def unit_of_work(self) -> UnitOfWork:
        return UnitOfWork(self.sessions)
