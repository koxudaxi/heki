"""Short texts about products for lists and stickers."""

from __future__ import annotations

from depot.models.catalog.product import Product


def supplier_label(product: Product) -> str:
    """Where a product comes from, `Nordlicht GmbH (DE)`."""
    supplier = product.supplier
    return f"{supplier.name} ({supplier.country})"


def shelf_label(product: Product) -> str:
    return f"{product.sku} {product.name}"[:40]
