"""Parsers for Wrapbook's server-rendered worker pages (pure functions, no I/O)."""

from __future__ import annotations

import re
from urllib.parse import parse_qs, urlparse

from bs4 import BeautifulSoup


def _soup(html: str) -> BeautifulSoup:
    s = BeautifulSoup(html, "lxml")
    for t in s(["script", "style", "svg", "noscript"]):
        t.decompose()
    return s


def _txt(el) -> str:
    return re.sub(r"\s+", " ", el.get_text(" ", strip=True)).strip() if el else ""


def money(s: str | None) -> float | None:
    """'$1,250.00' -> 1250.0 ; '-' / '' -> None ; '($5.00)' -> -5.0"""
    if not s:
        return None
    m = re.search(r"(\(?)-?\$?\s*([\d,]+(?:\.\d+)?)", s)
    if not m:
        return None
    v = float(m.group(2).replace(",", ""))
    return -v if m.group(1) or s.strip().startswith("-$") else v


def _id_from(href: str, kind: str) -> int | None:
    m = re.search(rf"/{kind}/(\d+)", href or "")
    return int(m.group(1)) if m else None


# ── /u/projects ──────────────────────────────────────────────────────────


def parse_projects(html: str) -> dict:
    s = _soup(html)
    current = []
    for card in s.select("div.card-next"):
        link = card.find("a", href=re.compile(r"^/u/projects/\d+/details"))
        if not link:
            continue
        p = {
            "id": _id_from(link["href"], "projects"),
            "company": _txt(card.select_one(".card-next__header h2")),
            "name": _txt(card.select_one(".card-next__header h3")),
            "job_title": _txt(card.select_one("h4")),
            "dates": None,
            "deal": None,
            "rate": None,
            "kit_rate": None,
            "flags": [],
        }
        for badge in card.select(".card-next__header .flex.gap-8 > *"):
            if _txt(badge):
                p["flags"].append(_txt(badge))
        for label in card.select("p.text-body-12-semibold"):
            values = []
            sib = label.find_next_sibling("p")
            while sib is not None and "text-body-12" in (sib.get("class") or []) \
                    and "text-body-12-semibold" not in (sib.get("class") or []):
                if _txt(sib):
                    values.append(_txt(sib))
                sib = sib.find_next_sibling("p")
            key = _txt(label).lower()
            if "date" in key:
                p["dates"] = values[0] if values else None
            elif "job" in key:
                for v in values:
                    if v.startswith("Rate:"):
                        p["rate"] = v.split(":", 1)[1].strip()
                    elif v.lower().startswith("kit/box"):
                        p["kit_rate"] = v.split(":", 1)[1].strip()
                    elif p["deal"] is None:
                        p["deal"] = v
        current.append(p)
    past = []
    heading = s.find(string=re.compile(r"Past Projects"))
    table = heading.find_next("table") if heading else None
    if table:
        for tr in table.find_all("tr"):
            tds = tr.find_all("td")
            a = tr.find("a", href=re.compile(r"/u/projects/\d+"))
            if len(tds) >= 3 and a:
                past.append({"id": _id_from(a["href"], "projects"), "name": _txt(tds[0]),
                             "company": _txt(tds[1]), "job_title": _txt(tds[2])})
    return {"current": current, "past": past}


# ── /u/projects/<id>/details ─────────────────────────────────────────────


def _table_rows(table) -> tuple[list[str], list]:
    headers = [_txt(th) for th in table.find_all("th")]
    rows = [tr for tr in table.find_all("tr") if tr.find("td")]
    return headers, rows


def parse_project_details(html: str) -> dict:
    s = _soup(html)
    title = s.find("title")
    out = {"submissions": [], "nav": {}}
    for a in s.find_all("a", href=True):
        t = _txt(a)
        if t in ("Dashboard", "Timecard & allowances", "Documents"):
            out["nav"][t] = a["href"]
    for table in s.find_all("table"):
        headers, rows = _table_rows(table)
        if not headers or "Week ending" not in headers[0]:
            continue
        for tr in rows:
            tds = tr.find_all("td")
            cells = [_txt(td) for td in tds]
            row = dict(zip(headers, cells))
            link = tr.find("a", href=re.compile(r"/submissions/\d+"))
            href = link["href"] if link else ""
            days = hours = None
            dh = row.get("Days Hours", "").replace("\xa0", " ")
            m = re.search(r"([\d.]+)\s*days?", dh)
            if m:
                days = float(m.group(1))
            m = re.search(r"([\d.]+)\s*hrs?", dh)
            if m:
                hours = float(m.group(1))
            out["submissions"].append({
                "id": _id_from(href, "submissions"),
                "week_ending": row.get("Week ending"),
                "days": days,
                "hours": hours,
                "allowances": None if row.get("Allowances") in (None, "", "-") else row.get("Allowances"),
                "gross": money(row.get("Gross")),
                "status": row.get("Timecard status"),
                "payments": None if row.get("Payments") in (None, "", "-") else row.get("Payments"),
                "created": re.sub(r"\s+", " ", row.get("Created on", "")),
                "editable": href.endswith("/edit"),
            })
        break
    out["title"] = _txt(title) if title else None
    return out


# ── /u/projects/<id>/submissions/<sid> (read view) ───────────────────────


def _clean_time(v: str) -> str | None:
    v = (v or "").strip()
    return None if v in ("", "-") else v


def parse_timecard(html: str) -> dict:
    s = _soup(html)
    days = []
    for blk in s.select("div.timecard-summary"):
        d = {
            "shift_id": int(m.group(1)) if (m := re.search(r"(\d+)$", blk.get("id", ""))) else None,
            "day": _txt(blk.select_one(".timecard-summary__title")),
            "gross": money(_txt(blk.select_one(".timecard-summary__gross-wages-amt"))),
            "times": {},
            "items": {},
        }
        for tr in blk.select("table.table-timecard-details tr"):
            label = _txt(tr.find("th"))
            if label.startswith("Meal"):
                ends = [_clean_time(x) for x in re.split(r"\s+[–-]\s+", _txt(tr.find("td")), maxsplit=1)]
                ends = (ends + [None, None])[:2]
                d["times"][label] = ends if any(ends) else None
            else:
                d["times"][label] = _clean_time(_txt(tr.find("td")))
        for item in blk.select(".timecard-summary__item"):
            k = _txt(item.select_one(".timecard-summary__item-title"))
            v = re.sub(r"\s*•\s*", " • ", _txt(item.select_one(".timecard-summary__item-data")))
            d["items"][k] = v
        days.append(d)

    def labelled(label: str) -> str | None:
        el = s.find(string=re.compile(rf"^\s*{re.escape(label)}\s*$"))
        if not el:
            return None
        nxt = el.find_next(string=lambda t: t.strip() and t.strip() != label)
        return re.sub(r"\s+", " ", nxt).strip() if nxt else None

    allowances = []
    for table in s.find_all("table"):
        headers, rows = _table_rows(table)
        if headers[:2] != ["Date", "Type"]:
            continue
        for tr in rows:
            cells = [_txt(td) for td in tr.find_all("td")]
            row = dict(zip(headers, cells))
            a = tr.find("a", href=re.compile(r"/u/projects/\d+/[a-z-]+/\d+"))
            allowances.append({
                "date": row.get("Date"), "type": row.get("Type"),
                "units": row.get("Units"), "status": row.get("Status"),
                "payment": row.get("Payment"), "total": money(row.get("Total amount")),
                "href": a["href"] if a else None,
            })
    week = badge = None
    selector = s.find(attrs={"data-tracking-id": "timecard.worker-week-selector"})
    if selector:
        b = selector.select_one(".badge")
        badge = _txt(b) if b else None
        m = re.search(r"[A-Z][a-z]{2} \d{2}, \d{4}", _txt(selector))
        week = m.group(0) if m else None
    if week is None:  # older markup: first week link in the dropdown
        for a in s.find_all("a", href=re.compile(r"/submissions/\d+$")):
            m = re.match(r"[A-Z][a-z]{2} \d{2}, \d{4}", _txt(a))
            if m:
                week = m.group(0)
                break
    sort_labels = {"Date", "Type", "Units", "Status", "Payment", "Total amount"}
    status = labelled("Status")
    status = badge or (None if status in sort_labels or (status or "").endswith("(ascending)") else status)
    payment = labelled("Payment")
    if payment in sort_labels or (payment or "").endswith("(ascending)"):
        payment = None
    notice = s.find(string=re.compile(r"W-9 form required"))
    return {
        "week_ending": week,
        "deal": labelled("Deal summary"),
        "gross": money(labelled("Gross wages")),
        "status": status,
        "payment": payment,
        "days": days,
        "allowances": allowances,
        "notices": ["W-9 form required for kit rentals"] if notice else [],
    }


# ── /u/projects/<id>/submissions/<sid>/edit (draft form) ─────────────────


TIME_FIELDS = (
    "localized_start_at", "localized_end_at",
    "localized_meal_1_start_at", "localized_meal_1_end_at",
    "localized_meal_2_start_at", "localized_meal_2_end_at",
)


def parse_timecard_form(html: str) -> dict:
    s = BeautifulSoup(html, "lxml")
    form = s.find("form", id=re.compile(r"^form_payables_submission_\d+"))
    if not form:
        return {"editable": False, "shifts": [], "allowance_types": []}
    shifts = {}
    for inp in form.find_all(["input", "select"], attrs={"name": re.compile(r"^payables_submission\[shifts_attributes\]")}):
        m = re.match(r"payables_submission\[shifts_attributes\]\[(\d+)\]\[(.+)\]$", inp["name"])
        if not m:
            continue
        idx, key = int(m.group(1)), m.group(2)
        sh = shifts.setdefault(idx, {"index": idx})
        if inp.name == "select":
            opt = inp.find("option", selected=True) or inp.find("option")
            sh[key] = opt.get("value") if opt else None
            sh[key + "_options"] = [(o.get("value"), _txt(o)) for o in inp.find_all("option")]
        else:
            key = key.replace("detail_attributes][", "")
            sh[key] = inp.get("value", "")
    types = []
    sel = form.find("select", attrs={"name": "payables_submission[value]"})
    if sel:
        for o in sel.find_all("option"):
            if o.get("value"):
                url = o["value"]
                q = parse_qs(urlparse(url).query)
                kind = urlparse(url).path.rstrip("/").split("/")[-2]
                types.append({"label": _txt(o), "kind": kind, "url": url,
                              "taxable": q.get("taxable", [None])[0],
                              "week_start": q.get("start_date", [None])[0]})
    week_start = next((t["week_start"] for t in types if t["week_start"]), None)
    return {
        "editable": True,
        "form_id": form.get("id"),
        "action": form.get("action"),
        "week_start": week_start,
        "shifts": [shifts[k] for k in sorted(shifts)],
        "allowance_types": types,
    }


# ── modal: /u/projects/<id>/submissions/new ──────────────────────────────


def parse_new_timecard_options(html: str) -> list[dict]:
    s = BeautifulSoup(html, "lxml")
    sel = s.find("select", attrs={"name": "start_date"})
    if not sel:
        return []
    return [{"start_date": o.get("value"), "week_ending": _txt(o)} for o in sel.find_all("option") if o.get("value")]


# ── modal: /u/projects/<id>/kit-rentals/<kid> ────────────────────────────


def parse_kit_rental(html: str) -> dict:
    s = _soup(html)
    lines = [l.strip() for l in s.get_text("\n").splitlines() if l.strip()]
    labels = ["Date of expense", "Daily amount", "Work location", "List kit items", "Status", "Payment", "Total amount"]
    out = {}
    for i, l in enumerate(lines):
        if l in labels:
            j = i + 1
            vals = []
            while j < len(lines) and lines[j] not in labels:
                vals.append(lines[j])
                j += 1
            out[l] = vals
    daily = out.get("Daily amount", [])
    return {
        "date": daily[0] if daily else None,
        "daily_amount": money(daily[1]) if len(daily) > 1 else None,
        "work_location": (out.get("Work location") or [None])[0],
        "items": "\n".join(out.get("List kit items", [])) or None,
        "status": (out.get("Status") or [None])[0],
        "payment": (out.get("Payment") or [None])[0],
        "total": money((out.get("Total amount") or [None])[0]),
    }


# ── payments tables ─────────────────────────────────────────────────────


def parse_payments(html: str) -> list[dict]:
    s = _soup(html)
    out = []
    for table in s.find_all("table"):
        headers, rows = _table_rows(table)
        if "Net pay" not in headers:
            continue
        for tr in rows:
            cells = [_txt(td) for td in tr.find_all("td")]
            row = dict(zip(headers, cells))
            stub = tr.find("a", href=re.compile(r"/paystub$"))
            pdf = tr.find("a", href=re.compile(r"/paystub\.pdf$"))
            out.append({
                "id": _id_from(stub["href"] if stub else (pdf["href"] if pdf else ""), "worker_payments"),
                "status": row.get("Status"),
                "entity": row.get("Production Entity"),
                "project": row.get("Project"),
                "items": row.get("Items"),
                "issued": row.get("Issued at") or row.get("Issued on"),
                "net_pay": money(row.get("Net pay")),
                "paystub": stub["href"] if stub else None,
                "paystub_pdf": pdf["href"] if pdf else None,
            })
    return out


def next_page_link(html: str) -> str | None:
    s = BeautifulSoup(html, "lxml")
    a = s.find("a", attrs={"rel": "next"}) or s.find("a", attrs={"aria-label": re.compile("next", re.I)})
    return a["href"] if a and a.get("href") and a["href"] != "#" else None


# ── /u/worker/tax-documents ──────────────────────────────────────────────


def parse_withholding_forms(html: str) -> list[dict]:
    """Tax withholdings tab: W-4, state forms (e.g. CA DE 4), W-9, with download/edit links."""
    s = _soup(html)
    out = []
    for tr in s.find_all("tr"):
        tds = tr.find_all("td")
        links = {(_txt(a) or "").lower(): a["href"] for a in tr.find_all("a", href=True)}
        dl = next((h for t, h in links.items() if t.startswith("download")), None)
        if not tds or not dl:
            continue
        out.append({"form": _txt(tds[0]), "download": dl, "edit": links.get("edit"), "view": links.get("view")})
    return out


def parse_year_end_forms(html: str) -> list[dict]:
    """End-of-year tab: W-2, 1099-MISC/NEC, EITC notices, each viewable as a PDF."""
    s = _soup(html)
    out = []
    for a in s.find_all("a", href=re.compile(r"^/u/worker/tax-documents/\d+$")):
        tr = a.find_parent("tr")
        name = _txt(tr.find("td")) if tr else _txt(a)
        name = re.sub(r"\s*\(Worker Copy\)\s*", "", name).strip()
        m = re.match(r"(\d{4})\s+(.*)", name)
        out.append({"id": _id_from(a["href"], "tax-documents"), "year": int(m.group(1)) if m else None,
                    "form": m.group(2) if m else name, "copy": "Worker Copy", "href": a["href"]})
    return out


# ── /u/projects/<id>/documents and /u/worker (onboarding) ───────────────


def parse_project_documents(html: str) -> dict:
    s = _soup(html)
    out = {"i9": None, "startwork": [], "shared": []}
    for table in s.find_all("table"):
        headers, rows = _table_rows(table)
        for tr in rows:
            cells = [_txt(td) for td in tr.find_all("td")]
            links = [a["href"] for a in tr.find_all("a", href=True)]
            row = dict(zip(headers, cells))
            if headers[:1] == ["Startwork"]:
                pdf = next((h for h in links if h.endswith(".pdf")), None)
                out["startwork"].append({
                    "document": cells[0], "your_signature": row.get("Your signature"),
                    "company_signature": row.get("Company signature"), "pdf": pdf,
                    "id": int(m.group(1)) if pdf and (m := re.search(r"/startwork/(\d+)", pdf)) else None,
                })
            elif headers[:1] == ["Document"] and cells and "I-9" in cells[0]:
                out["i9"] = {"status": row.get("Description"), "href": links[0] if links else None}
            elif headers[:1] == ["Document name"]:
                out["shared"].append({"name": cells[0], "description": row.get("Description"),
                                      "created": row.get("Created on"), "links": links})
    return out


def parse_onboarding_flags(html: str) -> dict:
    """Project id -> onboarding tooltip on the /u/projects cards (e.g. 'Onboarding complete')."""
    s = BeautifulSoup(html, "lxml")
    out = {}
    for card in s.select("div.card-next"):
        link = card.find("a", href=re.compile(r"^/u/projects/\d+/details"))
        if not link:
            continue
        tip = card.select_one(".card-next__body [data-tippy-content]")
        out[_id_from(link["href"], "projects")] = tip.get("data-tippy-content") if tip else None
    return out


def parse_worker_profile(html: str) -> dict:
    """/u/worker: account-level onboarding items (payment, loan-out, year-end delivery, demographics)."""
    s = _soup(html)
    items = {}
    for table in s.find_all("table"):
        headers = [_txt(th) for th in table.find_all("th")]
        rows = [tr for tr in table.find_all("tr") if tr.find("td")]
        if len(headers) > 1 and len(rows) == len(headers) - 1 and headers[0] == "Loan-Out Info":
            # Wrapbook renders the first item outside the table body; the rest line up 1:1.
            pairs = zip(headers[1:], rows)
        else:
            pairs = zip(headers, rows)
        for h, tr in pairs:
            items[h] = _txt(tr.find("td"))
    text = "\n".join(l.strip() for l in s.get_text("\n").splitlines() if l.strip())
    if "Loan-Out Info" not in items:
        headers = {_txt(th) for th in s.find_all("th")}
        for m in re.finditer(r"Loan-Out Info\n(.+)", text):
            if m.group(1) not in headers:
                items["Loan-Out Info"] = m.group(1)
                break
    return {"items": items, "ssn_on_file": "SSN:" in text}
