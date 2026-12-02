"""Earnings, paystub detail and year-to-date reporting (read-only).

Wrapbook's paystub HTML view (`/u/worker/worker_payments/<id>/paystub`) shows:
a header table (Net pay, Check date, Status), address cards (Worker, Controlling
employer, Payroll employer, Project, Worker classification, Job title), then
tables under h2 headings: Earnings, Deductions, Summary, Payments, Linked items.
Kit-only payments have no Earnings/Deductions tables, only Summary + Linked items.

The HTML gives only one "Gross pay" earnings line. The regular/OT/meal-penalty
split lives on the linked timecard, so `paystub(..., detail=True)` follows the
linked items and rebuilds the lines from what Wrapbook computed there. Wrapbook
shows no YTD figures on the HTML view or the PDF; year totals here are sums of
the stubs themselves.

Privacy: the worker's own address card is dropped, and bank account numbers are
reduced to their last 4 digits.
"""

from __future__ import annotations

import csv
import io
import json
import os
import re
import time
from datetime import datetime

from wrapbook_cli.core import parse, status

W9_KIT_THRESHOLD = 2000.0

# Linked-item URL segment -> earnings type
ALLOWANCE_KINDS = {
    "kit-rentals": "kit_rental",
    "meal-per-diems": "per_diem",
    "mileages": "mileage",
    "wardrobes": "wardrobe",
    "car-allowances": "car_allowance",
    "cell-phone-allowances": "phone_allowance",
    "computer-allowances": "computer_allowance",
    "living-allowances": "living_allowance",
    "meal-allowances": "meal_allowance",
    "expenses": "expense",
}

EXPORT_COLUMNS = ["date", "payment_id", "entity", "project", "kind", "type", "label", "amount",
                  "period_start", "period_end"]


class EarningsError(RuntimeError):
    pass


# ── helpers ──────────────────────────────────────────────────────────────


def parse_date(s: str | None) -> str | None:
    """'Nov 23, 2026' -> '2026-11-23' (None if it doesn't parse)."""
    if not s:
        return None
    s = re.sub(r"\s+", " ", s.strip())
    for fmt in ("%b %d, %Y", "%B %d, %Y", "%Y-%m-%d", "%m/%d/%Y"):
        try:
            return datetime.strptime(s, fmt).date().isoformat()
        except ValueError:
            continue
    return None


def parse_period(label: str) -> tuple[str | None, str | None]:
    """'Timecard Nov 8 - 14, 2026' / 'Oct 26 - Nov 1, 2026' / 'Dec 27, 2026 - Jan 2, 2027' -> ISO dates."""
    m = re.search(r"([A-Z][a-z]{2,8}) (\d{1,2})(?:, (\d{4}))? ?[-–] ?(?:([A-Z][a-z]{2,8}) )?(\d{1,2}), (\d{4})", label or "")
    if not m:
        return None, None
    m1, d1, y1, m2, d2, y2 = m.groups()
    end = parse_date(f"{m2 or m1} {d2}, {y2}")
    start = parse_date(f"{m1} {d1}, {y1 or y2}")
    if start and end and start > end and not y1:  # Dec 28 - Jan 3, 2027
        start = parse_date(f"{m1} {d1}, {int(y2) - 1}")
    return start, end


def classify_deduction(label: str) -> str:
    l = label.lower()
    if "federal income" in l or l.startswith("fit"):
        return "federal_income_tax"
    if "social security" in l or "oasdi" in l:
        return "social_security"
    if "medicare" in l:
        return "medicare"
    if re.search(r"\b(sdi|vdi|fli|pfl|pfml|sui|ui|disability|family leave)\b", l):
        return "state_disability"
    if "state" in l and "tax" in l:
        return "state_income_tax"
    if re.search(r"\b(local|city|county|school district)\b", l):
        return "local_tax"
    if "tax" in l or "fica" in l:
        return "other_tax"
    return "deduction"


def _mask_account(text: str) -> tuple[str, str | None]:
    m = re.search(r"[Xx*•]{2,}\s*(\d{2,})", text or "")
    if not m:
        return text, None
    last4 = m.group(1)[-4:]
    return text.replace(m.group(0), f"****{last4}"), last4


def _transient(e: Exception) -> bool:
    msg = str(e)
    return type(e).__name__ == "TargetClosedError" or "has been closed" in msg \
        or "Execution context was destroyed" in msg


def _retry(fn, attempts: int = 4):
    """The shared Chrome's anchor tab can close or navigate under us (other tools use the same
    browser); the backend then picks another tab on the next call, so retry a few times."""
    for i in range(attempts):
        try:
            return fn()
        except Exception as e:  # noqa: BLE001 - only transient CDP errors are retried
            if not _transient(e) or i == attempts - 1:
                raise
            time.sleep(0.5 * (i + 1))


def get_html(wb, path: str, frame: str | None = None) -> str:
    return _retry(lambda: wb.get_html(path, frame=frame))


def get_bytes(wb, path: str) -> bytes:
    return _retry(lambda: wb.get_bytes(path))


def _slug(s: str, n: int = 40) -> str:
    s = re.sub(r"[^A-Za-z0-9]+", "-", s or "unknown").strip("-")
    return (s[:n].rstrip("-") or "unknown")


# ── paystub HTML ─────────────────────────────────────────────────────────


def _section_tables(s) -> dict:
    """h2.text-header-24 heading -> its table (heading text as key)."""
    out = {}
    for h2 in s.find_all("h2"):
        title = parse._txt(h2)
        if title in ("Earnings", "Deductions", "Summary", "Payments", "Linked items"):
            t = h2.find_next("table")
            if t is not None:
                out[title] = t
    return out


def _two_col(table) -> list[tuple[str, str, object]]:
    rows = []
    for tr in table.find_all("tr"):
        tds = tr.find_all("td")
        if len(tds) >= 2:
            rows.append((parse._txt(tds[0]), parse._txt(tds[-1]), tds[0]))
    return rows


def _card(s, title: str):
    for card in s.select(".card-paystub"):
        h = card.find(["h2", "h3"])
        if h and parse._txt(h) == title:
            addr = card.find("address") or card
            lines = [re.sub(r"\s+", " ", x).strip() for x in addr.stripped_strings]
            return [x for x in lines if x]
    return None


def parse_paystub(html: str) -> dict:
    """Parse the paystub HTML view into a structured, privacy-masked breakdown."""
    s = parse._soup(html)
    out = {
        "net_pay": None, "check_date": None, "check_date_iso": None, "status": None,
        "entity": None, "entity_address": None, "payroll_employer": None, "project": None,
        "classification": None, "job_title": None,
        "earnings": [], "deductions": [], "taxes_total": 0.0, "other_deductions_total": 0.0,
        "gross": None, "total_deductions": None, "net": None,
        "payments": [], "linked_items": [], "period_start": None, "period_end": None,
        "pdf": None, "ytd": None,
    }
    head = s.select_one("table.table-simple")
    if head is not None:
        headers, rows = parse._table_rows(head)
        if rows:
            row = dict(zip(headers, [parse._txt(td) for td in rows[0].find_all("td")]))
            out["net_pay"] = parse.money(row.get("Net pay"))
            out["check_date"] = row.get("Check date")
            out["check_date_iso"] = parse_date(row.get("Check date"))
            out["status"] = row.get("Status")

    ce = _card(s, "Controlling employer")
    if ce:
        out["entity"], out["entity_address"] = ce[0], ", ".join(ce[1:]) or None
    pe = _card(s, "Payroll employer")
    if pe:
        out["payroll_employer"] = pe[0]
    for key, title in (("project", "Project"), ("classification", "Worker classification"), ("job_title", "Job title")):
        c = _card(s, title)
        out[key] = " ".join(c) if c else None

    sec = _section_tables(s)
    if "Earnings" in sec:
        out["earnings"] = [{"label": l, "amount": parse.money(v)} for l, v, _ in _two_col(sec["Earnings"])]
    total_ded_line = None
    if "Deductions" in sec:
        for l, v, _ in _two_col(sec["Deductions"]):
            if l.lower().startswith("total deductions"):
                total_ded_line = parse.money(v)
                continue
            cat = classify_deduction(l)
            amt = parse.money(v) or 0.0
            out["deductions"].append({"label": l, "amount": amt, "category": cat,
                                      "is_tax": cat != "deduction"})
    out["taxes_total"] = round(sum(d["amount"] for d in out["deductions"] if d["is_tax"]), 2)
    out["other_deductions_total"] = round(sum(d["amount"] for d in out["deductions"] if not d["is_tax"]), 2)
    if "Summary" in sec:
        summ = {l.lower(): parse.money(v) for l, v, _ in _two_col(sec["Summary"])}
        out["gross"] = summ.get("gross pay")
        out["total_deductions"] = summ.get("total deductions")
        out["net"] = summ.get("net pay")
    if out["total_deductions"] is None:
        out["total_deductions"] = total_ded_line
    if out["net"] is None:
        out["net"] = out["net_pay"]
    if out["gross"] is None and out["earnings"]:
        out["gross"] = next((e["amount"] for e in out["earnings"] if e["label"].lower() == "gross pay"), None)
    # Deductions not itemised (kit-only stubs): keep the total as one unclassified line.
    out["unitemized_deductions"] = round((out["total_deductions"] or 0.0) - out["taxes_total"]
                                         - out["other_deductions_total"], 2)

    if "Payments" in sec:
        headers, rows = parse._table_rows(sec["Payments"])
        for tr in rows:
            row = dict(zip(headers, [parse._txt(td) for td in tr.find_all("td")]))
            st, last4 = _mask_account(row.get("Status") or "")
            dm = re.search(r"on ([A-Z][a-z]{2} \d{1,2}, \d{4})", st)
            out["payments"].append({"method": row.get("Paid via"), "status": st or None,
                                    "account_last4": last4, "amount": parse.money(row.get("Amount")),
                                    "deposited_on": parse_date(dm.group(1)) if dm else None})

    if "Linked items" in sec:
        for l, v, td in _two_col(sec["Linked items"]):
            a = td.find("a", href=True)
            href = a["href"] if a else None
            m = re.search(r"/u/projects/(\d+)/([a-z-]+)/(\d+)", href or "")
            seg = m.group(2) if m else None
            if seg in ("timecards", "submissions") or l.lower().startswith("timecard"):
                kind = "wages"
            else:
                kind = ALLOWANCE_KINDS.get(seg, "allowance")
            start, end = parse_period(l) if kind == "wages" else (None, None)
            out["linked_items"].append({
                "label": l, "amount": parse.money(v), "type": kind, "href": href,
                "project_id": int(m.group(1)) if m else None, "item_id": int(m.group(3)) if m else None,
                "period_start": start, "period_end": end,
            })
    starts = [i["period_start"] for i in out["linked_items"] if i["period_start"]]
    ends = [i["period_end"] for i in out["linked_items"] if i["period_end"]]
    out["period_start"] = min(starts) if starts else None
    out["period_end"] = max(ends) if ends else None

    pdf = s.find("a", href=re.compile(r"/paystub\.pdf$"))
    out["pdf"] = pdf["href"] if pdf else None
    out["kit_total"] = round(sum(i["amount"] or 0 for i in out["linked_items"] if i["type"] == "kit_rental"), 2)
    out["allowances_total"] = round(sum(i["amount"] or 0 for i in out["linked_items"]
                                        if i["type"] not in ("wages",)), 2)
    out["check"] = _reconcile(out)
    return out


def _reconcile(st: dict) -> dict:
    """Does net = gross - deductions, and do linked items add up to gross?"""
    gross, ded, net = st.get("gross"), st.get("total_deductions") or 0.0, st.get("net")
    linked = round(sum(i["amount"] or 0 for i in st["linked_items"]), 2)
    return {
        "net_matches": None if gross is None or net is None else abs(gross - ded - net) <= 0.02,
        "linked_items_total": linked,
        "linked_matches_gross": None if gross is None or not st["linked_items"] else abs(linked - gross) <= 0.02,
    }


# ── detail from linked timecards / allowances ─────────────────────────────


_WAGE_SEG = re.compile(
    r"^\$([\d,]+\.\d{2})\s*•\s*(?:([\d.]+)\s*hrs?)?\s*(?:(\d+)\s*m)?\s*@\s*\$([\d,.]+)/h(?:\s*\(([\d.]+)x\))?")


def parse_timecard_wages(html: str) -> list[dict]:
    """Per-day wage items from a timecard read view, keeping every rate row.

    Overtime can have several rows in one item (1.5x and 2x), one `p.timecard-summary__item-data`
    each; parse.parse_timecard keeps only the first, so this reads them all.
    """
    s = parse._soup(html)
    days = []
    for blk in s.select("div.timecard-summary"):
        items = []
        for item in blk.select(".timecard-summary__item"):
            title = parse._txt(item.select_one(".timecard-summary__item-title"))
            items.append((title, [parse._txt(p) for p in item.select(".timecard-summary__item-data")]))
        days.append({"day": parse._txt(blk.select_one(".timecard-summary__title")),
                     "gross": parse.money(parse._txt(blk.select_one(".timecard-summary__gross-wages-amt"))),
                     "items": items})
    return days


_NON_PAY_ITEMS = {"Time Worked", "Time Recognized", "Work Location", "Rate"}


def wage_lines(days: list[dict]) -> list[dict]:
    """Aggregate per-day wage rows into regular / overtime (per multiplier) / meal penalty / other lines."""
    agg: dict[tuple, dict] = {}

    def add(key, label, typ, amount, hours=None, rate=None):
        e = agg.setdefault(key, {"type": typ, "label": label, "amount": 0.0, "hours": None, "rate": rate})
        e["amount"] = round(e["amount"] + (amount or 0.0), 2)
        if hours is not None:
            e["hours"] = round((e["hours"] or 0.0) + hours, 4)

    for d in days:
        for title, datas in d["items"]:
            if title in _NON_PAY_ITEMS:
                continue
            if title == "Standard Wages":
                typ = "regular"
            elif title == "Overtime Wages":
                typ = "overtime"
            elif title == "Meal Penalties":
                typ = "meal_penalty"
            else:
                typ = "other_wages"
            for v in datas:
                m = _WAGE_SEG.match(v.replace("\xa0", " "))
                if not m:
                    if "$" not in v:
                        continue
                    add((typ, title), {"regular": "Regular", "overtime": "Overtime",
                                       "meal_penalty": "Meal penalties"}.get(typ, title), typ, parse.money(v))
                    continue
                amt = float(m.group(1).replace(",", ""))
                hrs = float(m.group(2) or 0) + int(m.group(3) or 0) / 60
                rate, mult = float(m.group(4).replace(",", "")), m.group(5)
                if typ == "regular":
                    label = "Regular"
                elif typ == "overtime":
                    label = f"Overtime {mult}x" if mult else "Overtime"
                else:
                    label = title
                add((typ, title, mult), label, typ, amt, hrs, rate)
    return list(agg.values())


def _detail(wb, st: dict) -> None:
    lines, notes = [], []
    for li in st["linked_items"]:
        if li["type"] == "wages" and li["href"]:
            wl = wage_lines(parse_timecard_wages(get_html(wb, li["href"])))
            total = round(sum(x["amount"] for x in wl), 2)
            if wl and li["amount"] is not None and abs(total - li["amount"]) <= 0.02:
                for x in wl:
                    x.update({"source": li["label"], "period_start": li["period_start"], "period_end": li["period_end"]})
                lines.extend(wl)
                continue
            notes.append(f"{li['label']}: timecard wages don't add up to the paid amount "
                         "(partial or corrected payment), kept as one wages line")
            lines.append({"type": "wages", "label": li["label"], "amount": li["amount"], "source": li["label"],
                          "period_start": li["period_start"], "period_end": li["period_end"]})
        elif li["type"] != "wages" and li["project_id"] and li["item_id"] and li["type"] == "kit_rental":
            kr = parse.parse_kit_rental(get_html(wb, f"/u/projects/{li['project_id']}/kit-rentals/{li['item_id']}",
                                                 frame="modal_frame"))
            lines.append({"type": "kit_rental", "label": "Kit/box fee", "amount": li["amount"],
                          "daily_amount": kr.get("daily_amount"), "date": kr.get("date"),
                          "status": kr.get("status"), "source": li["label"]})
        else:
            lines.append({"type": li["type"], "label": li["label"], "amount": li["amount"], "source": li["label"]})
    st["earnings_detail"] = lines
    st["detail_notes"] = notes
    st["check"]["detail_matches_gross"] = (
        None if st["gross"] is None or not lines
        else abs(round(sum(x["amount"] or 0 for x in lines), 2) - st["gross"]) <= 0.02)


def paystub(wb, payment_id: int, detail: bool = False) -> dict:
    st = parse_paystub(get_html(wb, f"/u/worker/worker_payments/{payment_id}/paystub"))
    st["payment_id"] = payment_id
    if st["net"] is None and st["gross"] is None:
        raise EarningsError(f"Payment {payment_id} has no paystub breakdown (is the id right?)")
    if detail:
        _detail(wb, st)
    return st


# ── all payments / year summary ──────────────────────────────────────────


def total_pages(html: str) -> int | None:
    m = re.search(r'data-wb--pagination--component-total-pages-value="(\d+)"', html)
    return int(m.group(1)) if m else None


def all_payments(wb, max_pages: int = 500) -> list[dict]:
    """Every payment in /u/worker/payments, across all pages, with an ISO issued date."""
    first = get_html(wb, "/u/worker/payments")
    pages = total_pages(first)
    if pages:
        out, seen = [], set()
        for n in range(1, min(pages, max_pages) + 1):
            html = first if n == 1 else get_html(wb, f"/u/worker/payments?page={n}")
            for r in parse.parse_payments(html):
                if r["id"] not in seen:
                    seen.add(r["id"])
                    out.append(r)
    else:
        out = _retry(lambda: status.payments(wb, None, max_pages))
    for r in out:
        r["issued_iso"] = parse_date(r.get("issued"))
    return out


def payments_for_year(payments: list[dict], year: int) -> list[dict]:
    return [p for p in payments if (p.get("issued_iso") or "").startswith(f"{year}-")]


def summarize(stubs: list[dict], year: int) -> dict:
    """Pure: roll parsed stubs (each with payment_id/entity/project) up by entity and project."""
    def blank():
        return {"payments": 0, "gross": 0.0, "taxes": 0.0, "deductions": 0.0, "total_deductions": 0.0,
                "net": 0.0, "wages": 0.0, "kit_rentals": 0.0, "other_allowances": 0.0,
                "by_tax": {}}

    def add(b, st):
        b["payments"] += 1
        b["gross"] += st.get("gross") or 0.0
        b["taxes"] += st.get("taxes_total") or 0.0
        b["deductions"] += st.get("other_deductions_total") or 0.0
        b["total_deductions"] += st.get("total_deductions") or 0.0
        b["net"] += st.get("net") or 0.0
        for li in st.get("linked_items", []):
            k = "wages" if li["type"] == "wages" else "kit_rentals" if li["type"] == "kit_rental" else "other_allowances"
            b[k] += li["amount"] or 0.0
        for d in st.get("deductions", []):
            b["by_tax"][d["category"]] = b["by_tax"].get(d["category"], 0.0) + d["amount"]
        if st.get("unitemized_deductions"):
            b["by_tax"]["unitemized"] = b["by_tax"].get("unitemized", 0.0) + st["unitemized_deductions"]

    def rnd(b):
        for k, v in list(b.items()):
            if isinstance(v, float):
                b[k] = round(v, 2)
        b["by_tax"] = {k: round(v, 2) for k, v in sorted(b["by_tax"].items())}
        return b

    total, ents = blank(), {}
    for st in stubs:
        ent = st.get("entity") or "(unknown entity)"
        e = ents.setdefault(ent, {"entity": ent, **blank(), "projects": {}})
        p = e["projects"].setdefault(st.get("project") or "(unknown project)", {"project": st.get("project"), **blank()})
        for b in (total, e, p):
            add(b, st)
    entities = []
    for e in sorted(ents.values(), key=lambda x: -x["gross"]):
        e["projects"] = [rnd(p) for p in sorted(e["projects"].values(), key=lambda x: -x["gross"])]
        rnd(e)
        e["w9_1099_misc"] = e["kit_rentals"] >= W9_KIT_THRESHOLD
        entities.append(e)
    return {
        "year": year,
        "totals": rnd(total),
        "entities": entities,
        "w9_1099_misc_entities": [e["entity"] for e in entities if e["w9_1099_misc"]],
        "w9_threshold": W9_KIT_THRESHOLD,
        "unreconciled": [st.get("payment_id") for st in stubs if st.get("check", {}).get("net_matches") is False],
    }


def year_stubs(wb, year: int, detail: bool = False, payments: list[dict] | None = None) -> list[dict]:
    pays = payments_for_year(payments if payments is not None else all_payments(wb), year)
    stubs = []
    for p in pays:
        st = paystub(wb, p["id"], detail=detail)
        st.setdefault("entity", None)
        st["entity"] = st["entity"] or p.get("entity")
        st["project"] = st["project"] or p.get("project")
        st["issued_iso"] = p.get("issued_iso")
        st["list_net_pay"] = p.get("net_pay")
        stubs.append(st)
    return stubs


def earnings_summary(wb, year: int) -> dict:
    pays = all_payments(wb)
    stubs = year_stubs(wb, year, payments=pays)
    out = summarize(stubs, year)
    in_year = payments_for_year(pays, year)
    out["payments_list_net"] = round(sum(p.get("net_pay") or 0.0 for p in in_year), 2)
    out["payments_list_count"] = len(in_year)
    out["matches_payments_list"] = abs(out["payments_list_net"] - out["totals"]["net"]) <= 0.01
    return out


# ── accounting export ─────────────────────────────────────────────────────


def export_rows(stubs: list[dict]) -> list[dict]:
    """One row per paystub line. Income is positive, withholdings negative, so a stub's rows sum to net."""
    rows = []
    for st in stubs:
        base = {"date": st.get("check_date_iso") or st.get("issued_iso"), "payment_id": st.get("payment_id"),
                "entity": st.get("entity"), "project": st.get("project")}
        income = st.get("earnings_detail")
        if income is None:
            income = [{"type": li["type"], "label": li["label"], "amount": li["amount"],
                       "period_start": li.get("period_start"), "period_end": li.get("period_end")}
                      for li in st.get("linked_items", [])]
            if not income or st.get("check", {}).get("linked_matches_gross") is False:
                income = [{"type": "gross", "label": "Gross pay", "amount": st.get("gross")}]
        for x in income:
            rows.append({**base, "kind": "earning", "type": x["type"], "label": x["label"],
                         "amount": round(x["amount"] or 0.0, 2),
                         "period_start": x.get("period_start"), "period_end": x.get("period_end")})
        for d in st.get("deductions", []):
            rows.append({**base, "kind": "tax" if d["is_tax"] else "deduction", "type": d["category"],
                         "label": d["label"], "amount": -round(d["amount"], 2),
                         "period_start": st.get("period_start"), "period_end": st.get("period_end")})
        if st.get("unitemized_deductions"):
            rows.append({**base, "kind": "deduction", "type": "unitemized", "label": "Total deductions (not itemised)",
                         "amount": -round(st["unitemized_deductions"], 2),
                         "period_start": st.get("period_start"), "period_end": st.get("period_end")})
    rows.sort(key=lambda r: (r["date"] or "", r["payment_id"] or 0))
    return rows


def render_export(rows: list[dict], fmt: str = "csv") -> str:
    if fmt == "json":
        return json.dumps(rows, indent=2)
    buf = io.StringIO()
    w = csv.DictWriter(buf, fieldnames=EXPORT_COLUMNS)
    w.writeheader()
    for r in rows:
        w.writerow({k: r.get(k) for k in EXPORT_COLUMNS})
    return buf.getvalue()


def export_year(wb, year: int, fmt: str = "csv", detail: bool = False) -> tuple[str, list[dict]]:
    rows = export_rows(year_stubs(wb, year, detail=detail))
    return render_export(rows, fmt), rows


# ── PDFs ─────────────────────────────────────────────────────────────────


def stub_filename(p: dict) -> str:
    return f"{p.get('issued_iso') or 'undated'}-{_slug(p.get('entity'))}-{p['id']}.pdf"


def download_pdf(wb, payment_id: int, out_path: str) -> dict:
    data = get_bytes(wb, f"/u/worker/worker_payments/{payment_id}/paystub.pdf")
    if not data.startswith(b"%PDF-"):
        raise EarningsError(f"Wrapbook did not return a PDF for payment {payment_id}")
    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    with open(out_path, "wb") as f:
        f.write(data)
    return {"payment_id": payment_id, "path": os.path.abspath(out_path), "bytes": len(data)}


def download_year_pdfs(wb, year: int, out_dir: str, overwrite: bool = False) -> list[dict]:
    os.makedirs(out_dir, exist_ok=True)
    res = []
    for p in payments_for_year(all_payments(wb), year):
        path = os.path.join(out_dir, stub_filename(p))
        if os.path.exists(path) and not overwrite:
            res.append({"payment_id": p["id"], "path": os.path.abspath(path), "bytes": os.path.getsize(path),
                        "skipped": True})
            continue
        res.append({**download_pdf(wb, p["id"], path), "skipped": False})
    return res
