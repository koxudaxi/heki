The accountants sort the exported invoices by hand. A column can do it for them.

Add a last column `state` to the file `invoice_csv()` in `depot/services/billing/export.py` writes:
`credit` for a credit note, which is an invoice with a negative amount and stays one after it was
settled, `paid` for any other invoice that was paid, and `open` for the rest. Add or change the
tests.
