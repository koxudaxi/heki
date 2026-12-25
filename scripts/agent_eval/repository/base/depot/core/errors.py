"""The errors the back office raises on purpose."""

from __future__ import annotations


class DepotError(Exception):
    """An error whose text may be shown to a user."""


class NotFoundError(DepotError):
    """A record the caller named does not exist."""


class RuleError(DepotError):
    """A request that breaks a rule of the business."""


class IntegrationError(DepotError):
    """Another company's system answered with something unusable."""
