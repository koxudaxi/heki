"""Shipments and the parcels in them."""

from __future__ import annotations

from datetime import date

from sqlalchemy import ForeignKey, String
from sqlalchemy.orm import Mapped, mapped_column, relationship

from depot.core.db import Base
from depot.models.sales.order import Order


class Shipment(Base):
    __tablename__ = "logistics_shipment"

    id: Mapped[int] = mapped_column(primary_key=True)
    order_id: Mapped[int] = mapped_column(ForeignKey(Order.id), index=True)
    country: Mapped[str] = mapped_column(String(2))
    ships_on: Mapped[date]
    express: Mapped[bool] = mapped_column(default=False)

    order: Mapped[Order] = relationship()
    parcels: Mapped[list[Parcel]] = relationship(
        back_populates="shipment", order_by="Parcel.id", cascade="all, delete-orphan"
    )


class Parcel(Base):
    __tablename__ = "logistics_parcel"

    id: Mapped[int] = mapped_column(primary_key=True)
    shipment_id: Mapped[int] = mapped_column(ForeignKey(Shipment.id), index=True)
    weight_g: Mapped[int]
    label: Mapped[str | None] = mapped_column(String(40), default=None)

    shipment: Mapped[Shipment] = relationship(back_populates="parcels")
