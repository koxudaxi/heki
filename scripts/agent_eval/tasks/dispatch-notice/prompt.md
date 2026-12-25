Customers call about their mails: the number in them is not the one the shop shows.

The mails of `depot/services/sales/notices.py` print the serial of the order. They should print the
public number, `DE-2026-004711`, exactly as the answers of the API do. Everything else in the mails
stays as it is. Add tests for it.
