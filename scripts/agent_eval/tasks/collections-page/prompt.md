The people who collect open invoices get a page that lists the customers they pick, several
hundred at a time.

Add to `depot/services/billing/collections.py`

    collection_rows(session: Session, customer_ids: Sequence[int]) -> list[CollectionRow]

`CollectionRow` is a frozen dataclass with `number` and `name` of the customer, `open_cents` (what
the customer owes in total, 0 for nothing) and `standing` (the credit standing the customer's own
page shows). The rows are in the order of `customer_ids`. An id without a customer has no row.
Add tests for it.
