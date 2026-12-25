The buyers want to see on the page of a product who is cheapest.

Give `ProductPage` in `depot/services/catalog/product_page.py` a last field `cheapest`: a tuple with the names
of the suppliers of the three cheapest offers, the cheapest first, with the freight counted in. With
fewer than three offers it is shorter. Add tests for it.
