Customers with a contract get a discount, and the offers we send them ignore it.

`quote()` in `depot/services/pricing/quotations.py` should take `contract_discount_percent` of the
customer off the price of every product. The unit price is rounded as elsewhere in the pricing, and the total
is the sum of the lines with the rounded prices. A customer without a contract pays what they pay
today. Add tests for it.
