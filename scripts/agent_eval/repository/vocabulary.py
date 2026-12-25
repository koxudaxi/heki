"""The areas, records and fields the generated part of the repository is made of."""

from __future__ import annotations

from dataclasses import dataclass

AREAS: dict[str, tuple[str, ...]] = {
    "sales": (
        "campaign", "lead", "visit", "complaint", "contact_note", "bonus_plan",
        "sample_request", "trade_fair",
    ),
    "catalog": (
        "category", "brochure", "photo_set", "hazard_sheet", "bundle", "barcode_range",
        "translation", "size_chart",
    ),
    "logistics": (
        "carrier_contract", "customs_form", "loading_plan", "pickup_window", "transit_damage",
        "return_label", "depot_gate", "delivery_round",
    ),
    "billing": (
        "dunning_step", "payment_plan", "bank_statement", "credit_note", "tax_report",
        "cost_centre", "expense_claim", "cash_count",
    ),
    "stock": (
        "stock_count", "shelf_label", "storage_zone", "expiry_check", "stock_transfer",
        "scrap_note", "quarantine_lot", "reorder_rule",
    ),
    "pricing": (
        "price_round", "rebate_tier", "market_survey", "margin_target", "seasonal_price",
        "price_dispute", "bulk_agreement", "competitor_price",
    ),
    "purchasing": (
        "purchase_request", "supplier_audit", "framework_deal", "delivery_schedule",
        "price_alert", "sourcing_case", "import_permit", "supplier_score",
    ),
    "returns": (
        "return_case", "repair_order", "refund_check", "inspection_photo", "restock_batch",
        "warranty_claim", "exchange_offer", "disposal_run",
    ),
    "fleet": (
        "vehicle", "service_visit", "fuel_card", "driver_shift", "toll_record", "tyre_change",
        "accident_report", "leasing_contract",
    ),
    "staffing": (
        "shift_plan", "training_course", "leave_request", "time_sheet", "temp_worker",
        "safety_briefing", "skill_record", "team_roster",
    ),
    "quality": (
        "trial_protocol", "defect_report", "calibration", "audit_finding", "sample_lot",
        "corrective_action", "supplier_warning", "measuring_tool",
    ),
    "facilities": (
        "cleaning_round", "energy_reading", "lift_check", "fire_drill", "key_handout",
        "room_booking", "repair_ticket", "waste_pickup",
    ),
}

AREA_WORDS = {
    "sales": "sales",
    "catalog": "the catalog",
    "logistics": "logistics",
    "billing": "billing",
    "stock": "the stock",
    "pricing": "pricing",
    "purchasing": "purchasing",
    "returns": "the returns desk",
    "fleet": "the fleet",
    "staffing": "staffing",
    "quality": "quality control",
    "facilities": "the buildings",
}

GROUPS: tuple[tuple[str, tuple[str, str, str]], ...] = (
    ("zone", ("north", "south", "yard")),
    ("team", ("early", "late", "night")),
    ("channel", ("phone", "shop", "field")),
    ("building", ("hall-1", "hall-2", "annex")),
    ("segment", ("retail", "trade", "public")),
    ("origin", ("customer", "supplier", "internal")),
)

MEASURES: tuple[tuple[str, str], ...] = (
    ("units", "planned_units"),
    ("minutes", "budget_minutes"),
    ("cost_cents", "limit_cents"),
    ("weight_g", "allowed_g"),
    ("pages", "ordered_pages"),
    ("distance_km", "agreed_km"),
    ("points", "target_points"),
    ("cartons", "booked_cartons"),
)

DAYS = ("due_on", "starts_on", "checked_on", "signed_on", "expected_on", "opened_on")

FLAGS = ("urgent", "approved", "insured", "external", "recurring", "confidential")

STATUSES: tuple[tuple[str, str, str, str], ...] = (
    ("draft", "open", "done", "dropped"),
    ("planned", "running", "finished", "stopped"),
    ("received", "in_review", "accepted", "rejected"),
    ("new", "assigned", "solved", "withdrawn"),
    ("requested", "granted", "used", "expired"),
)


@dataclass(frozen=True)
class Record:
    """One generated table with the names of its fields."""

    area: str
    name: str
    parent: str | None
    group: str
    group_values: tuple[str, str, str]
    first: str
    second: str
    day: str
    flag: str
    statuses: tuple[str, str, str, str]

    @property
    def plural(self) -> str:
        if self.name.endswith("y"):
            return self.name[:-1] + "ies"
        if self.name.endswith(("s", "x", "ch", "sh")):
            return self.name + "es"
        return self.name + "s"

    @property
    def cls(self) -> str:
        return "".join(part.capitalize() for part in self.name.split("_"))

    @property
    def words(self) -> str:
        return self.name.replace("_", " ")

    @property
    def plural_words(self) -> str:
        return self.plural.replace("_", " ")
