"""Submission status, payments, paystubs and week exports."""

from __future__ import annotations

import csv
import io
import os

from wrapbook_cli.core import parse


def payments(wb, project_id: int | None = None, max_pages: int = 20) -> list[dict]:
    path = f"/u/projects/{project_id}/payments" if project_id else "/u/worker/payments"
    out, seen = [], set()
    for _ in range(max_pages):
        html = wb.get_html(path, frame="project_worker_payments_index" if project_id else None)
        rows = [r for r in parse.parse_payments(html) if r["id"] not in seen]
        if not rows:
            break
        seen.update(r["id"] for r in rows)
        out.extend(rows)
        nxt = parse.next_page_link(html)
        if not nxt:
            break
        path = nxt
    return out


def download_paystub(wb, payment_id: int, out_path: str) -> dict:
    data = wb.get_bytes(f"/u/worker/worker_payments/{payment_id}/paystub.pdf")
    if not data.startswith(b"%PDF-"):
        raise RuntimeError("Wrapbook did not return a PDF for this paystub")
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    with open(out_path, "wb") as f:
        f.write(data)
    return {"payment_id": payment_id, "path": os.path.abspath(out_path), "bytes": len(data)}


EXPORT_COLUMNS = ["week_ending", "day", "start", "meal_1", "meal_2", "end", "time_worked",
                  "time_recognized", "location", "standard_wages", "overtime_wages", "meal_penalties", "day_gross"]


def week_rows(tc: dict) -> list[dict]:
    rows = []
    for d in tc["days"]:
        t, it = d["times"], d["items"]
        rows.append({
            "week_ending": tc.get("week_ending"),
            "day": d["day"],
            "start": t.get("Start"),
            "meal_1": "-".join(t["Meal 1"]) if t.get("Meal 1") else None,
            "meal_2": "-".join(t["Meal 2"]) if t.get("Meal 2") else None,
            "end": t.get("End"),
            "time_worked": it.get("Time Worked"),
            "time_recognized": it.get("Time Recognized"),
            "location": it.get("Work Location"),
            "standard_wages": parse.money(it.get("Standard Wages")),
            "overtime_wages": parse.money(it.get("Overtime Wages")),
            "meal_penalties": parse.money(it.get("Meal Penalties")),
            "day_gross": d["gross"],
        })
    return rows


def export_week(tc: dict, fmt: str = "csv") -> str:
    rows = week_rows(tc)
    if fmt == "json":
        import json

        return json.dumps({"timecard": {k: v for k, v in tc.items() if k != "days"}, "days": rows}, indent=2)
    buf = io.StringIO()
    w = csv.DictWriter(buf, fieldnames=EXPORT_COLUMNS)
    w.writeheader()
    for r in rows:
        w.writerow(r)
    for a in tc.get("allowances", []):
        w.writerow({"week_ending": tc.get("week_ending"), "day": f"{a['type']} {a['date']}",
                    "day_gross": a["total"]})
    return buf.getvalue()
