"""Products and the suppliers they come from."""

from __future__ import annotations

from datetime import date

from sqlalchemy import ForeignKey, String
from sqlalchemy.orm import Mapped, mapped_column, relationship

from depot.core.db import Base


class Supplier(Base):
    __tablename__ = "catalog_supplier"

    id: Mapped[int] = mapped_column(primary_key=True)
    name: Mapped[str] = mapped_column(String(120))
    country: Mapped[str] = mapped_column(String(2), default="DE")

    approvals: Mapped[list[SupplierApproval]] = relationship()


class SupplierApproval(Base):
    """That the quality team lets us buy from a supplier, up to and with a day."""

    __tablename__ = "catalog_supplier_approval"

    id: Mapped[int] = mapped_column(primary_key=True)
    supplier_id: Mapped[int] = mapped_column(ForeignKey(Supplier.id), index=True)
    valid_until: Mapped[date]


class Product(Base):
    __tablename__ = "catalog_product"

    id: Mapped[int] = mapped_column(primary_key=True)
    sku: Mapped[str] = mapped_column(String(24), unique=True)
    name: Mapped[str] = mapped_column(String(120))
    supplier_id: Mapped[int] = mapped_column(ForeignKey(Supplier.id), index=True)
    list_price_cents: Mapped[int]
    weight_g: Mapped[int]
    active: Mapped[bool] = mapped_column(default=True)

    supplier: Mapped[Supplier] = relationship()
