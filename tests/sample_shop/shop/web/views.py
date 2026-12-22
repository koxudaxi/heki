from shop.domain.pricing import with_tax


def render_price(amount: float) -> str:
    return f"{with_tax(amount):.2f} EUR"
