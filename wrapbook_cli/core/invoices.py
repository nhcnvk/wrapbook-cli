"""Contractor invoices, PCards and the agent (representation) request.

What Wrapbook actually shows a worker (mapped 2026-12-01, see notes/invoices.md):

- A contractor deal ("Rate: Invoice based payment") has no separate invoice
  object or route on the worker side. The worker's "invoice" is the weekly
  submission at /u/projects/<pid>/submissions/<sid>: the page reads "My Timecard /
  Enter expenses for the week of work" and its line items are expenses and
  kit/box fees, each opened in a modal (/u/projects/<pid>/<kind>/<item_id>).
  Payments are ordinary worker payments with a paystub PDF; there is no
  invoice PDF (`/submissions/<sid>.pdf` answers 406).
- A new invoice is a new weekly submission: the "New timecard" modal at
  /u/projects/<pid>/submissions/new (POST /u/projects/<pid>/submissions, field
  start_date).
- PCards: no worker route, nav link or data on this account.
- Agent request: modal /u/projects/<pid>/representation_request/new, POST
  /u/projects/<pid>/representation_request, field representation_request[agent_email].
"""

from __future__ import annotations

import os
import re

from wrapbook_cli.core import parse, projects
from wrapbook_cli.utils.wrapbook_backend import WrapbookError

INVOICE_RATE = "Invoice based payment"
ITEM_KINDS = ("kit-rentals", "expenses", "meal-per-diems", "mileages", "wardrobes", "car-allowances",
              "cell-phone-allowances", "computer-allowances", "living-allowances", "meal-allowances")
PCARD_PROBES = ("/u/pcards", "/u/worker/pcards")
_PCARD_RE = re.compile(r"p-?card|card[_-]transactions|spend[_-]?card", re.I)
_EMAIL_RE = re.compile(r"^[^@\s]+@[^@\s]+\.[^@\s]+$")


class InvoiceError(WrapbookError):
    pass


# ── parsers (pure) ───────────────────────────────────────────────────────


def is_invoice_based(project: dict) -> bool:
    """True for a contractor deal paid by invoice (from a /u/projects card or a dashboard header)."""
    rate = (project.get("rate") or "").strip()
    deal = (project.get("deal") or "").strip()
    return rate.lower() == INVOICE_RATE.lower() or INVOICE_RATE.lower() in deal.lower()


def parse_project_header(html: str) -> dict:
    """Dashboard header of /u/projects/<pid>/details: title, metrics and the Actions menu."""
    s = parse._soup(html)
    metrics = {}
    for blk in s.select("#project_worker_metrics .metric-block"):
        label = parse._txt(blk.select_one(".metric-block__label-text"))
        if label:
            metrics[label] = parse._txt(blk.select_one(".metric-block__metric")) or None
    actions = [parse._txt(x) for x in s.select("#project_worker_actions_dropdown .dropdown-menu__item")]
    agent = s.find("a", href=re.compile(r"/representation_request/new$"))
    return {
        "name": parse._txt(s.select_one(".page-header__title")) or None,
        "company": parse._txt(s.select_one(".page-header__description")) or None,
        "dates": metrics.get("Start/end dates"),
        "role": metrics.get("Role"),
        "rate": metrics.get("Rate"),
        "payday": metrics.get("Payday"),
        "department": metrics.get("Department"),
        "actions": [a for a in actions if a],
        "agent_request_path": agent["href"] if agent else None,
        "has_agent": bool(s.find(string=re.compile(r"has an agent for this deal")) and not agent),
    }


def parse_invoice(html: str, submission_id: int | None = None) -> dict:
    """A contractor submission (the worker's weekly invoice): header, deal, line items."""
    s = parse._soup(html)
    week = status = None
    btn = s.select_one('[data-tracking-id="timecard.worker-week-selector"]')
    if btn:
        badge = btn.select_one(".badge")
        status = parse._txt(badge) or None
        if badge:
            badge.extract()
        week = parse._txt(btn) or None
    if week is None and submission_id:
        a = s.find("a", href=re.compile(rf"/submissions/{submission_id}$"))
        m = re.match(r"[A-Z][a-z]{2} \d{2}, \d{4}", parse._txt(a)) if a else None
        week = m.group(0) if m else None
    deal = s.select_one("details.accordion .accordion__content")
    items = []
    for table in s.find_all("table"):
        headers, rows = parse._table_rows(table)
        if headers[:2] != ["Date", "Type"]:
            continue
        for tr in rows:
            row = dict(zip(headers, [parse._txt(td) for td in tr.find_all("td")]))
            a = tr.find("a", href=re.compile(r"/u/projects/\d+/[a-z-]+/\d+"))
            href = a["href"] if a else None
            m = re.search(r"/u/projects/\d+/([a-z-]+)/(\d+)", href or "")
            items.append({
                "date": row.get("Date"), "type": row.get("Type"), "units": row.get("Units"),
                "status": row.get("Status"), "payment": row.get("Payment"),
                "total": parse.money(row.get("Total amount")),
                "kind": m.group(1) if m else None, "item_id": int(m.group(2)) if m else None,
                "href": href,
            })
    heading = parse._txt(s.select_one(".page-header__description"))
    return {
        "week_ending": week,
        "status": status,
        "deal": re.sub(r"\s+", " ", parse._txt(deal)).strip() or None,
        "description": heading or None,
        "invoice_based": INVOICE_RATE.lower() in parse._txt(deal).lower(),
        "items": items,
        "items_total": round(sum(i["total"] or 0 for i in items), 2),
        "notices": ["W-9 form required for kit rentals"] if s.find(string=re.compile(r"W-9 form required")) else [],
    }


def parse_item(html: str) -> dict:
    """An expense/allowance modal (table.table-modal-expense label/value pairs + footer total)."""
    s = parse._soup(html)
    fields, files, payment_id = {}, [], None
    for table in s.select("table.table-modal-expense"):
        ths = [parse._txt(th) for th in table.find_all("th")]
        tds = table.find_all("td")
        for label, td in zip(ths, tds):
            fields[label] = parse._txt(td) or None
            if label.startswith("Attached"):
                files = [parse._txt(a) for a in td.find_all("a")]
            pa = td.find("a", href=re.compile(r"/worker_payments/\d+"))
            if pa:
                payment_id = parse._id_from(pa["href"], "worker_payments")
    total = s.select_one(".modal-expense__amt")
    title = parse._txt(s.select_one("#modal-title"))
    return {
        "title": title or None,
        "type": re.sub(r"^View\s+", "", title) or None,
        "date": fields.get("Date of expense"),
        "amount": parse.money(fields.get("Amount") or fields.get("Daily amount")),
        "work_location": fields.get("Work location"),
        "notes": fields.get("Notes") or fields.get("List kit items"),
        "attachments": files,
        "status": fields.get("Status"),
        "payment": fields.get("Payment"),
        "payment_id": payment_id,
        "total": parse.money(parse._txt(total)) if total else None,
        "fields": fields,
    }


def parse_new_invoice_form(html: str) -> dict:
    """The 'New timecard' modal, which is how a contractor starts a week's invoice."""
    s = parse._soup(html)
    form = s.find("form", attrs={"action": re.compile(r"/u/projects/\d+/submissions$")})
    if not form:
        return {"available": False, "action": None, "weeks": []}
    sel = form.find("select", attrs={"name": "start_date"})
    weeks = [{"start_date": o.get("value"), "week_ending": parse._txt(o), "selected": o.has_attr("selected")}
             for o in (sel.find_all("option") if sel else []) if o.get("value")]
    return {"available": True, "action": form.get("action"), "method": (form.get("method") or "post").upper(),
            "fields": sorted({i.get("name") for i in form.find_all(["input", "select"]) if i.get("name")}
                             - {"authenticity_token"}),
            "weeks": weeks}


def parse_agent_form(html: str) -> dict:
    s = parse._soup(html)
    form = s.find("form", attrs={"action": re.compile(r"/representation_request$")})
    if not form:
        return {"available": False}
    inp = form.find("input", attrs={"name": "representation_request[agent_email]"})
    buttons = [parse._txt(b) for b in form.find_all("button") if parse._txt(b)]
    return {"available": True, "title": parse._txt(s.select_one("#modal-title")) or None,
            "action": form.get("action"), "method": (form.get("method") or "post").upper(),
            "field": inp.get("name") if inp else None,
            "required": bool(inp and inp.has_attr("required")),
            "buttons": buttons,
            "message": parse._txt(form.select_one(".modal__content p")) or None}


def pcard_links(html: str) -> list[dict]:
    s = parse._soup(html)
    return [{"text": parse._txt(a), "href": a["href"]} for a in s.find_all("a", href=True)
            if _PCARD_RE.search(a["href"]) or re.search(r"\bp-?card\b", parse._txt(a), re.I)]


# ── live reads ───────────────────────────────────────────────────────────


def project_header(wb, project_id: int) -> dict:
    d = parse_project_header(wb.get_html(f"/u/projects/{project_id}/details"))
    d["project_id"] = project_id
    d["invoice_based"] = is_invoice_based(d)
    return d


def invoice_projects(wb) -> list[dict]:
    return [p for p in projects.list_projects(wb)["current"] if is_invoice_based(p)]


def list_invoices(wb, project_id: int | None = None) -> list[dict]:
    if project_id:
        h = project_header(wb, project_id)
        if not h["invoice_based"]:
            raise InvoiceError(f"Project {project_id} is not an invoice-based (contractor) deal "
                               f"(rate: {h['rate']}). Use `status submissions` for timecards.")
        targets = [(project_id, h["name"])]
    else:
        targets = [(p["id"], p["name"]) for p in invoice_projects(wb)]
    out = []
    for pid, name in targets:
        for s in projects.project_details(wb, pid)["submissions"]:
            out.append({"project_id": pid, "project": name, "invoice_id": s["id"],
                        "week_ending": s["week_ending"], "items": s["allowances"], "gross": s["gross"],
                        "status": s["status"], "payments": s["payments"], "created": s["created"],
                        "editable": s["editable"]})
    return out


def find_invoice_project(wb, invoice_id: int) -> int:
    for p in invoice_projects(wb):
        if any(s["id"] == invoice_id for s in projects.project_details(wb, p["id"])["submissions"]):
            return p["id"]
    raise InvoiceError(f"Invoice {invoice_id} is not on any current invoice-based project; pass --project")


def item_detail(wb, project_id: int, kind: str, item_id: int) -> dict:
    d = parse_item(wb.get_html(f"/u/projects/{project_id}/{kind}/{item_id}", frame="modal_frame"))
    d.update({"project_id": project_id, "kind": kind, "item_id": item_id})
    return d


def get_invoice(wb, project_id: int, invoice_id: int, details: bool = True, max_pages: int = 10) -> dict:
    path = f"/u/projects/{project_id}/submissions/{invoice_id}"
    inv, seen = None, set()
    for _ in range(max_pages):
        html = wb.get_html(path)
        page = parse_invoice(html, invoice_id)
        if inv is None:
            inv = page
        else:
            inv["items"].extend(i for i in page["items"] if (i["kind"], i["item_id"]) not in seen)
        seen.update((i["kind"], i["item_id"]) for i in page["items"])
        nxt = parse.next_page_link(html)
        if not nxt or nxt == path:
            break
        path = nxt
    inv["items_total"] = round(sum(i["total"] or 0 for i in inv["items"]), 2)
    row = next((s for s in projects.project_details(wb, project_id)["submissions"] if s["id"] == invoice_id), None)
    inv.update({"project_id": project_id, "invoice_id": invoice_id,
                "gross": row["gross"] if row else None, "payments": row["payments"] if row else None,
                "created": row["created"] if row else None})
    if details:
        for it in inv["items"]:
            if it["kind"] and it["item_id"]:
                d = item_detail(wb, project_id, it["kind"], it["item_id"])
                it.update({k: d[k] for k in ("amount", "work_location", "notes", "attachments", "payment_id")})
    inv["payment_ids"] = sorted({i["payment_id"] for i in inv["items"] if i.get("payment_id")})
    return inv


def download_invoice(wb, project_id: int, invoice_id: int, out_path: str) -> dict:
    """Wrapbook has no invoice PDF for workers; save the paystub PDF(s) of the payments that paid it."""
    inv = get_invoice(wb, project_id, invoice_id)
    if not inv["payment_ids"]:
        raise InvoiceError(f"Invoice {invoice_id} has no payment yet, so there is no PDF to download "
                           "(Wrapbook gives workers no invoice PDF, only paystubs)")
    base, ext = os.path.splitext(out_path)
    ext = ext or ".pdf"
    files = []
    for pid in inv["payment_ids"]:
        data = wb.get_bytes(f"/u/worker/worker_payments/{pid}/paystub.pdf")
        if not data.startswith(b"%PDF-"):
            raise InvoiceError(f"Wrapbook did not return a PDF for payment {pid}")
        path = out_path if len(inv["payment_ids"]) == 1 else f"{base}-{pid}{ext}"
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        with open(path, "wb") as f:
            f.write(data)
        files.append({"payment_id": pid, "path": os.path.abspath(path), "bytes": len(data)})
    return {"project_id": project_id, "invoice_id": invoice_id, "kind": "paystub", "files": files}


def new_invoice_form(wb, project_id: int) -> dict:
    d = parse_new_invoice_form(wb.get_html(f"/u/projects/{project_id}/submissions/new", frame="modal_frame"))
    d["project_id"] = project_id
    return d


def pcard_status(wb) -> dict:
    """Look for any PCard surface: nav links on the worker pages, then the likely routes."""
    links = []
    for path in ("/u/projects", "/u/worker"):
        links.extend(pcard_links(wb.get_html(path)))
    probed = {}
    for path in PCARD_PROBES:
        try:
            wb.get_html(path)
            probed[path] = 200
        except WrapbookError as e:
            m = re.search(r"HTTP (\d+)", str(e))
            if not m:
                raise
            probed[path] = int(m.group(1))
    available = bool(links) or any(v == 200 for v in probed.values())
    return {"available": available, "links": links, "probed": probed,
            "message": "PCard pages found" if available else
            "No PCard on this Wrapbook account: no PCard link in the worker navigation and no worker PCard route."}


# ── writes (dry run unless apply=True) ───────────────────────────────────


_JS_FORM_DATA = """sel => { const f = document.querySelector(sel); if (!f) return null;
  return [...new FormData(f).entries()].filter(([k]) => k !== 'authenticity_token')
    .map(([k, v]) => [k, v instanceof File ? `<file ${v.name} ${v.size}B>` : v]); }"""

# The modal buttons sit in a hidden <dialog>, and "Cancel" is also type=submit, so
# submit through the named button with requestSubmit (only ever reached with apply=True).
_JS_REQUEST_SUBMIT = """([sel, btn]) => { const f = document.querySelector(sel);
  const b = f.querySelector(btn); if (!b) throw new Error('submit button not found: ' + btn);
  f.requestSubmit(b); }"""


def create_invoice(wb, project_id: int, start_date: str, apply: bool = False) -> dict:
    """Start a contractor's weekly invoice (Wrapbook's 'New timecard' modal). Dry run unless apply=True."""
    h = project_header(wb, project_id)
    if not h["invoice_based"]:
        raise InvoiceError(f"Project {project_id} is not invoice-based (rate: {h['rate']}); "
                           "use `week new` to start a timecard")
    sel = f'form[action="/u/projects/{project_id}/submissions"]'
    with wb._tab(f"/u/projects/{project_id}/submissions/new") as page:
        if page.locator(sel).count() == 0:
            raise InvoiceError("New-invoice form not found on this project")
        select = page.locator(f'{sel} select[name="start_date"]')
        options = select.evaluate("s => [...s.options].filter(o => o.value).map(o => [o.value, o.text.trim()])")
        if start_date not in [o[0] for o in options]:
            raise InvoiceError(f"Week starting {start_date} is not open. Open weeks: "
                               + ", ".join(f"{v} (ending {t})" for v, t in options))
        select.select_option(start_date)
        result = {"project_id": project_id, "action": f"/u/projects/{project_id}/submissions", "method": "POST",
                  "start_date": start_date, "week_ending": dict(options)[start_date],
                  "options": options, "form_data": page.evaluate(_JS_FORM_DATA, sel), "applied": False}
        if apply:
            with page.expect_navigation(wait_until="networkidle", timeout=60000):
                page.evaluate(_JS_REQUEST_SUBMIT, [sel, 'button[data-tracking-id="timecard.worker-new-create"]'])
            result["applied"] = True
            result["after_url"] = page.url
            m = re.search(r"/submissions/(\d+)", page.url)
            result["invoice_id"] = int(m.group(1)) if m else None
        return result


def request_agent(wb, project_id: int, agent_email: str, apply: bool = False) -> dict:
    """Fill 'Request to add agent'. Dry run unless apply=True (which notifies the production)."""
    if not _EMAIL_RE.match(agent_email or ""):
        raise InvoiceError(f"Not an email address: {agent_email!r}")
    h = project_header(wb, project_id)
    if not h["agent_request_path"]:
        raise InvoiceError(f"Project {project_id} offers no 'Request to add an agent' action"
                           + (" (this deal already has an agent)" if h["has_agent"] else ""))
    sel = f'form[action="/u/projects/{project_id}/representation_request"]'
    with wb._tab(h["agent_request_path"]) as page:
        if page.locator(sel).count() == 0:
            raise InvoiceError("Agent request form not found")
        # The modal's <dialog> stays hidden when the route is opened as a page, so set the
        # value through the DOM (as Turbo would leave it) and use the browser's own validation.
        field = page.locator(f'{sel} [name="representation_request[agent_email]"]')
        valid = field.evaluate("""(el, v) => { el.value = v;
            el.dispatchEvent(new Event('input', {bubbles: true}));
            el.dispatchEvent(new Event('change', {bubbles: true}));
            return el.checkValidity(); }""", agent_email)
        if not valid:
            raise InvoiceError(f"Wrapbook's form rejects {agent_email!r} as an email")
        result = {"project_id": project_id, "project": h["name"],
                  "action": f"/u/projects/{project_id}/representation_request", "method": "POST",
                  "form_data": page.evaluate(_JS_FORM_DATA, sel), "applied": False}
        if apply:
            with page.expect_navigation(wait_until="networkidle", timeout=60000):
                page.evaluate(_JS_REQUEST_SUBMIT, [sel, 'button[type=submit]:not([data-action*="close"])'])
            result["applied"] = True
            result["after_url"] = page.url
        return result
