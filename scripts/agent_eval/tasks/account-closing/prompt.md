When an account is closed, its open orders stay in the system and somebody cancels them by hand.

`AccountDesk.close()` in `depot/services/sales/accounts.py` should cancel the open orders of the customer
as well: those that are new or confirmed. The reason is `the account was closed`. Orders that were shipped or
cancelled before stay as they are, and an account that is closed already still raises an error.
Add tests for it.
