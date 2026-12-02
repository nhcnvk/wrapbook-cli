"""Import a work week from Crew Call's job report CSV ("<Job> Report - <initials>.csv").

The report has one block per work day:

    SHOOT DAY 01,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,...,WRAP,PM TRAVEL
    10/14/26,,0.0,8:00 AM,1:18 PM,2:18 PM,1.0,7:30 PM,7:30 PM,0.0,7:30 PM,0.0

followed by pay loading lines, optional CHARGEABLE MILEAGE (with a TOTAL: row),
and a driving estimate. Crew Call's own pay maths is ignored: Wrapbook computes
pay from the times.
"""

from __future__ import annotations

import csv
import io
import re
from datetime import datetime

from wrapbook_cli.core.timecard import build_day

_DAY_HDR = re.compile(r"^(?P<name>[A-Z][A-Z ]*DAY \d+)$")


def _iso(d: str) -> str:
    for fmt in ("%m/%d/%y", "%m/%d/%Y", "%Y-%m-%d"):
        try:
            return datetime.strptime(d.strip(), fmt).date().isoformat()
        except ValueError:
            continue
    raise ValueError(f"unrecognised Crew Call date {d!r}")


def parse_crewcall_report(text: str) -> dict:
    rows = list(csv.reader(io.StringIO(text)))
    job = {}
    if len(rows) > 1 and rows[0][:1] == ["JOB NAME"]:
        job = {"name": rows[1][0], "company": rows[1][1] if len(rows[1]) > 1 else None}
    totals = {}
    for i, r in enumerate(rows):
        if r[:2] == ["LABOR", "EQUIPMENT"] and i + 1 < len(rows):
            vals = rows[i + 1]
            totals = {h.lower(): float(v) for h, v in zip(r, vals) if v.replace(".", "", 1).isdigit()}
    days = []
    current = None
    for i, r in enumerate(rows):
        if r and _DAY_HDR.match(r[0].strip()) and "CALL" in r:
            hdr = r
            vals = rows[i + 1] if i + 1 < len(rows) else []
            col = {h.strip(): (vals[j].strip() if j < len(vals) else "") for j, h in enumerate(hdr)}
            meals = []
            for n in ("1ST", "2ND"):
                ms, me, ml = col.get(f"{n} MEAL START"), col.get(f"{n} MEAL END"), col.get(f"{n} MEAL LENGTH")
                try:
                    length = float(ml or 0)
                except ValueError:
                    length = 0
                if ms and me and length > 0 and ms != me:
                    meals.append(f"{ms}-{me}")
            current = {
                "label": r[0].strip().title(),
                "date": _iso(vals[0]),
                "start": col.get("CALL"),
                "end": col.get("WRAP"),
                "meals": meals,
                "am_travel_h": float(col.get("AM TRAVEL") or 0),
                "pm_travel_h": float(col.get("PM TRAVEL") or 0),
                "mileage_miles": None,
            }
            days.append(current)
        elif current and r[:1] == ["CHARGEABLE MILEAGE"]:
            j = i + 1
            while j < len(rows) and rows[j] and rows[j][0] != "TOTAL:":
                j += 1
            if j < len(rows) and rows[j]:
                try:
                    current["mileage_miles"] = float(rows[j][2])
                except (IndexError, ValueError):
                    pass
    return {"job": job, "totals": totals, "days": days}


def crewcall_to_days(report: dict) -> tuple[list[dict], list[str]]:
    """Turn parsed report days into validated Wrapbook day entries (+ notes for the user)."""
    out, notes = [], []
    for d in report["days"]:
        entry = build_day(d["date"], d["start"], d["end"], d["meals"])
        entry["source"] = d["label"]
        out.append(entry)
        if d["am_travel_h"] or d["pm_travel_h"]:
            notes.append(f"{d['date']} {d['label']}: Crew Call logged travel "
                         f"({d['am_travel_h']}h AM / {d['pm_travel_h']}h PM). It was not entered; "
                         "Wrapbook's Left Hotel/Arr. Hotel fields are not on this project's form.")
        if d["mileage_miles"]:
            notes.append(f"{d['date']} {d['label']}: {d['mileage_miles']} chargeable miles. This CLI doesn't "
                         "enter mileage yet; add it in Wrapbook (Mileage allowance) if the production pays it.")
    if report.get("totals", {}).get("equipment"):
        notes.append(f"Crew Call shows ${report['totals']['equipment']:,.2f} equipment. Add it with `kit add`.")
    return out, notes
