"""Timecard day edits: time parsing, validation, and the field map for Wrapbook's form.

Wrapbook computes hours, overtime, meal penalties and gross. This module only
turns what the user typed into the values Wrapbook's time pickers accept
(flatpickr format ``h:iK``, e.g. ``8:00AM``), and catches obvious input errors
before anything reaches the browser.
"""

from __future__ import annotations

import re
from datetime import date as _date

FIELD_MAP = {
    "start": "localized_start_at",
    "end": "localized_end_at",
    "meal1_start": "localized_meal_1_start_at",
    "meal1_end": "localized_meal_1_end_at",
    "meal2_start": "localized_meal_2_start_at",
    "meal2_end": "localized_meal_2_end_at",
}


class TimeError(ValueError):
    pass


def parse_time(s: str) -> int:
    """Parse a clock time to minutes after midnight.

    Accepts '07:00', '7:00', '19:30', '7am', '7:30 pm', '7:30PM', '0730',
    and decimal hours like '7.5' (= 7:30) or '19.25'.
    """
    if s is None:
        raise TimeError("empty time")
    t = s.strip().lower()
    if re.fullmatch(r"\d{1,2}\.\d+", t):
        h, frac = t.split(".")
        return _check(int(h), round(float("0." + frac) * 60), s)
    m = re.fullmatch(r"(\d{1,2})(?::?(\d{2}))?\s*([ap])\.?m?\.?", t)
    if m:
        h, mi, ap = int(m.group(1)), int(m.group(2) or 0), m.group(3)
        if not 1 <= h <= 12:
            raise TimeError(f"bad 12-hour time: {s!r}")
        h = h % 12 + (12 if ap == "p" else 0)
        return _check(h, mi, s)
    m = re.fullmatch(r"(\d{1,2}):(\d{2})", t) or re.fullmatch(r"(\d{2})(\d{2})", t)
    if m:
        return _check(int(m.group(1)), int(m.group(2)), s)
    m = re.fullmatch(r"(\d{1,2})", t)
    if m:
        return _check(int(m.group(1)), 0, s)
    raise TimeError(f"can't read time {s!r} (try 07:00, 7am, 19:30 or 7.5)")


def _check(h: int, mi: int, raw: str) -> int:
    if not (0 <= h <= 23 and 0 <= mi <= 59):
        raise TimeError(f"time out of range: {raw!r}")
    return h * 60 + mi


def to_wrapbook(minutes: int) -> str:
    """Minutes after midnight -> flatpickr 'h:iK' ('8:00AM', '12:30PM', '12:05AM')."""
    minutes %= 24 * 60
    h, mi = divmod(minutes, 60)
    ap = "AM" if h < 12 else "PM"
    h12 = h % 12 or 12
    return f"{h12}:{mi:02d}{ap}"


def to_24h(minutes: int) -> str:
    minutes %= 24 * 60
    return f"{minutes // 60:02d}:{minutes % 60:02d}"


def parse_range(s: str) -> tuple[int, int]:
    """'13:00-13:30' / '1pm-1:30pm' / '1pm to 1:30pm' -> (start, end) minutes."""
    parts = re.split(r"\s*(?:-|–|to)\s*", s.strip(), maxsplit=1)
    if len(parts) != 2:
        raise TimeError(f"meal must be a range like 13:00-13:30, got {s!r}")
    return parse_time(parts[0]), parse_time(parts[1])


def _span(start: int, end: int) -> tuple[int, int]:
    """Unroll an end time past midnight onto the start's timeline."""
    return start, end if end > start else end + 24 * 60


def build_day(date: str, start: str | None = None, end: str | None = None,
              meals: list[str] | None = None, clear: bool = False) -> dict:
    """Validate one day's entry and return {"date", "fields", "summary", "warnings"}.

    ``fields`` uses Wrapbook form field names; values are '' to clear.
    """
    try:
        _date.fromisoformat(date)
    except ValueError:
        raise TimeError(f"date must be YYYY-MM-DD, got {date!r}")
    if clear:
        return {"date": date, "fields": {f: "" for f in FIELD_MAP.values()},
                "summary": {"cleared": True}, "warnings": []}
    if not start or not end:
        raise TimeError("both --start and --end are required (or use clear-day)")
    meals = meals or []
    if len(meals) > 2:
        raise TimeError("Wrapbook allows at most 2 meals per day")
    s, e = _span(parse_time(start), parse_time(end))
    warnings = []
    if e - s >= 24 * 60:
        raise TimeError("end time must differ from start time")
    if e > 24 * 60:
        warnings.append("Wrap is past midnight. Check the day in Wrapbook after saving: "
                        "overnight handling in Wrapbook's time-only fields is unverified.")
    fields = {FIELD_MAP["start"]: to_wrapbook(s), FIELD_MAP["end"]: to_wrapbook(e),
              FIELD_MAP["meal1_start"]: "", FIELD_MAP["meal1_end"]: "",
              FIELD_MAP["meal2_start"]: "", FIELD_MAP["meal2_end"]: ""}
    meal_minutes = 0
    last_end = s
    for i, m in enumerate(meals, 1):
        ms, me = parse_range(m)
        ms = ms if ms >= s else ms + 24 * 60
        me = me if me >= ms else me + 24 * 60
        if not (s <= ms < me <= e):
            raise TimeError(f"meal {i} ({m}) must fall inside the work day {to_24h(s)}-{to_24h(e)}")
        if ms < last_end:
            raise TimeError(f"meal {i} ({m}) overlaps the previous meal")
        last_end = me
        meal_minutes += me - ms
        fields[FIELD_MAP[f"meal{i}_start"]] = to_wrapbook(ms)
        fields[FIELD_MAP[f"meal{i}_end"]] = to_wrapbook(me)
    worked = e - s - meal_minutes
    return {
        "date": date,
        "fields": fields,
        "summary": {"start": to_24h(s), "end": to_24h(e),
                    "meals": [m for m in meals], "hours_on_clock": round(worked / 60, 2)},
        "warnings": warnings,
    }


def copy_day(day: dict, to_date: str) -> dict:
    out = {"date": to_date, "fields": dict(day["fields"]), "summary": dict(day.get("summary", {})),
           "warnings": list(day.get("warnings", []))}
    _date.fromisoformat(to_date)
    return out
