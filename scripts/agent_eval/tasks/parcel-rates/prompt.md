The parcel carrier gets its rates into our system tomorrow. A colleague wrote the module before the
holidays and it never went in. Add it as `depot/integrations/carriers/parcel_rates.py`:

```python
"""What the parcel carrier asks for a parcel."""

from __future__ import annotations

from depot.core.http import get_json


def parcel_rate_cents(base_url: str, country: str, grams: int) -> int:
    """The price of one parcel. The carrier has a price for every started kilogram."""
    answer = get_json(f"{base_url}/v2/rates/{country.lower()}")
    kilograms = -(-grams // 1000)
    return answer.get("cents_per_kilogram") * kilograms + answer.get("base_cents")
```

mypy does not accept the last line yet. The checks have to pass before it goes in. Add tests for it.
