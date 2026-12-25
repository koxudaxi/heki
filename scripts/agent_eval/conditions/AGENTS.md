# depot

The back office of a wholesaler: orders, stock, shipments and billing. Python 3.13 with SQLAlchemy 2.
Requests are `async` functions behind the router in `depot/core/routing.py`, the work below them is
synchronous. Production runs PostgreSQL behind a pool of 20 connections, the tests run SQLite.

| Folder | What is in it |
| --- | --- |
| `depot/api` | the request handlers |
| `depot/jobs` | what runs at night |
| `depot/services` | what the business does |
| `depot/integrations` | the systems of other companies |
| `depot/repositories` | the queries |
| `depot/models` | the tables |
| `depot/domain` | calculations |
| `depot/core` | what every layer uses |

Each layer has a folder for each area (`sales`, `catalog`, `logistics`, ...). The tests are in `tests`,
in the same folders. `tests/builders.py` makes the records they need.

## Commands

Run these before you finish a change. All three pass on `main`.

```sh
ruff check .
mypy
python -m pytest
```

`python -m depot GET /shipments/17/charge` answers one request, from the database `DEPOT_DATABASE` names.

## Conventions

- Amounts are whole cents in names that end with `_cents`. `depot.core.money` rounds them.
- Functions and methods are typed, and `mypy` runs in strict mode.
- A public function whose name does not say it all has a docstring of one or two sentences.
- New behavior comes with tests, and the released functions keep their signatures.

## Rules

$rules
