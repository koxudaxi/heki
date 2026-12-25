"""Finding products by the words of their name."""

from __future__ import annotations

from sqlalchemy import select
from sqlalchemy.orm import Session

from depot.core.batches import batches
from depot.models.catalog.product import Product


class SearchIndex:
    """The words of every product's name, read once and then kept.

    A product whose name changed has to be announced. The next search reads it again.
    """

    def __init__(self, session: Session) -> None:
        self._session = session
        self._words: dict[int, frozenset[str]] = {}
        self._stale: set[int] = set()
        self._loaded = False

    def announce(self, product_id: int) -> None:
        self._stale.add(product_id)

    def search(self, text: str) -> list[int]:
        """The ids of the products whose name has every word of `text`."""
        self._refresh()
        wanted = _words(text)
        return sorted(key for key, words in self._words.items() if wanted and wanted <= words)

    def _refresh(self) -> None:
        if not self._loaded:
            self._words = {
                product.id: _words(product.name)
                for product in self._session.scalars(select(Product))
            }
            self._loaded = True
        for batch in batches(sorted(self._stale)):
            for product in self._session.scalars(select(Product).where(Product.id.in_(batch))):
                self._words[product.id] = _words(product.name)
        self._stale.clear()


def _words(text: str) -> frozenset[str]:
    return frozenset(text.casefold().split())
