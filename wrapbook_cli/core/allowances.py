"""Kit/box fee entries (Wrapbook's `payable_kit_rental` form)."""

from __future__ import annotations

import os
from datetime import date as _date


class KitError(ValueError):
    pass


def build_kit(date: str, daily: float, units: float = 1, items: str | None = None,
              items_file: str | None = None, files: list[str] | None = None) -> dict:
    """Validate a kit/box fee and return the values for Wrapbook's form.

    ``daily`` is the per-unit (per-day) amount, ``units`` is days. ``items`` is the
    kit list text that goes in "List kit items"; ``items_file`` reads it from a file.
    ``files`` are attachments (inventory sheet, quote PDF) uploaded with the fee.
    """
    try:
        _date.fromisoformat(date)
    except ValueError:
        raise KitError(f"date must be YYYY-MM-DD, got {date!r}")
    if daily is None or daily <= 0:
        raise KitError("--daily must be a positive amount")
    if units is None or units <= 0:
        raise KitError("--units must be positive")
    if items_file:
        with open(items_file, encoding="utf-8") as f:
            items = f.read().strip()
    files = [os.path.abspath(p) for p in (files or [])]
    for p in files:
        if not os.path.isfile(p):
            raise KitError(f"attachment not found: {p}")
    if not (items and items.strip()) and not files:
        raise KitError("give the kit list (--items / --items-file) or attach an inventory file (--file); "
                       "productions need one to approve a kit fee")
    return {
        "date": date,
        "units": units,
        "unit_amount": round(float(daily), 2),
        "total": round(float(daily) * float(units), 2),
        "notes": (items or "").strip(),
        "files": files,
    }


def kit_list_from_lines(lines: list[tuple[str, float, float]], days: float = 1) -> str:
    """[(name, daily_rate, qty)] -> the item list text used in past Wrapbook kit fees."""
    out = []
    subtotal = 0.0
    for name, rate, qty in lines:
        line_total = rate * qty
        subtotal += line_total
        qty_txt = f" × {qty:g}" if qty != 1 else ""
        out.append(f"• {name}: ${rate:,.0f}/day{qty_txt} = ${line_total:,.0f}")
    out.append(f"Gear subtotal: ${subtotal:,.0f}/day")
    if days != 1:
        out.append(f"{days:g} days: ${subtotal * days:,.0f}")
    return "\n".join(out)
