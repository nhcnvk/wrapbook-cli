"""Account settings, paid sick leave, timecard notes and project contacts.

Profile, tax, bank and notification settings are read-only here. PII is masked
before it leaves this module: SSN and bank account show the last 4 digits only,
phone shows the last 4, the street address is reduced to its state, and date of
birth is dropped.

The only writes are two dry-run-by-default form fills: a paid sick time request
and a timecard note. They read back FormData and click Wrapbook's own submit
button only when apply=True.
"""

from __future__ import annotations

import json
import re
from datetime import date as _date

from wrapbook_cli.core import parse
from wrapbook_cli.core.parse import _id_from, _soup, _txt
from wrapbook_cli.utils.wrapbook_backend import WrapbookError


class AccountError(WrapbookError):
    pass


# ── masking ──────────────────────────────────────────────────────────────


def last4(s: str | None) -> str | None:
    """Last 4 digits of whatever digits s holds ('***-**-1234' -> '1234')."""
    digits = re.sub(r"\D", "", s or "")
    return digits[-4:] if len(digits) >= 4 else None


def mask_ssn(s: str | None) -> str | None:
    l4 = last4(s)
    return f"***-**-{l4}" if l4 else None


def mask_digits(text: str | None) -> str | None:
    """Cut every run of 5+ digits (or masked digits like ****1234) down to ****NNNN."""
    if text is None:
        return None
    return re.sub(r"[*•xX#\d][*•xX#\d-]{3,}\d{4}\b|\d{5,}",
                  lambda m: "****" + m.group(0)[-4:], text)


def _state_of(address: str | None) -> str | None:
    m = re.search(r",\s*([A-Z]{2})\s+\d{5}", address or "")
    return m.group(1) if m else None


def _hours(s: str | None) -> float | None:
    m = re.search(r"(-?[\d,]*\.?\d+)\s*hrs?", s or "")
    return float(m.group(1).replace(",", "")) if m else None


# ── /u/worker + /user: account profile ───────────────────────────────────


_EDIT_LINKS = {
    "Edit personal tax information": "personal_tax_info",
    "Payment Method": "payment_method",
    "Loan-Out Info": "loan_out",
    "Demographic Questionnaire": "demographics",
    "End of Year Tax Forms": "year_end_delivery",
    "Paid Sick Leave": "paid_sick_leave",
}


def parse_worker_header(html: str) -> dict:
    """The /u/worker profile card, masked. DOB is never returned."""
    s = _soup(html)
    info = s.select_one(".worker-details") or s
    name = s.select_one(".profile__name")
    email = info.select_one("p.email")
    phone = info.select_one("p.phone")
    address = info.select_one("p.address")
    ssn = info.select_one("p.ssn")
    dob = info.select_one("p.dob")
    return {
        "name": _txt(name) or None,
        "email": _txt(email) or None,
        "phone_last4": last4(_txt(phone)) if phone else None,
        "address_on_file": bool(address and _txt(address)),
        "address_state": _state_of(_txt(address)) if address else None,
        "ssn": mask_ssn(_txt(ssn)) if ssn else None,
        "dob_on_file": bool(dob and _txt(dob)),
    }


def parse_worker_links(html: str) -> dict:
    """Edit/view routes on /u/worker, keyed by section (for pointing the user at the right page)."""
    s = _soup(html)
    out = {}
    for a in s.find_all("a", href=True):
        t = _txt(a)
        if t in _EDIT_LINKS:
            out[_EDIT_LINKS[t]] = a["href"]
            continue
        tr = a.find_parent("tr")
        th = tr.find("th") if tr else None
        if th and _txt(th) in _EDIT_LINKS:
            out[_EDIT_LINKS[_txt(th)]] = re.sub(r"^https://app\.wrapbook\.com", "", a["href"])
    return out


def parse_user_settings(html: str) -> dict:
    """/user: login-level settings (emails, MFA, saved signature). Phone is masked."""
    s = _soup(html)
    rows = {}
    for tr in s.find_all("tr"):
        th = tr.find("th")
        if th:
            rows[_txt(th)] = tr
    emails = []
    if "Emails" in rows:
        for span in rows["Emails"].select("span.pii"):
            stack = span.parent
            emails.append({"email": _txt(span), "primary": "Primary" in _txt(stack)})
    sig = rows.get("Saved signature")
    sig_td = sig.find("td") if sig else None
    sig_text = _txt(sig_td) if sig_td else ""
    roles = rows.get("Role(s)")
    roles_td = roles.find("td") if roles else None
    return {
        "name": _txt(rows["Name"].find("td")) if "Name" in rows else None,
        "roles": _txt(roles_td) or None if roles_td else None,
        "emails": emails,
        "phone_last4": last4(_txt(rows["Phone"].find("td"))) if "Phone" in rows else None,
        "mfa_settings": "/user/mfa_auth0s" if "Multi-factor authentication" in rows else None,
        "saved_signature": sig_text.split(" Remove")[0] if sig_text.startswith("Saved") else None,
    }


def masked_profile_items(items: dict) -> dict:
    """parse_worker_profile items with account numbers cut to the last 4."""
    return {k: mask_digits(v) for k, v in items.items()}


def account_profile(wb) -> dict:
    worker_html = wb.get_html("/u/worker")
    prof = parse.parse_worker_profile(worker_html)
    return {
        "worker": parse_worker_header(worker_html),
        "items": masked_profile_items(prof["items"]),
        "links": parse_worker_links(worker_html),
        "user": parse_user_settings(wb.get_html("/user")),
    }


# ── /user/subscriptions: notification settings (read only) ───────────────


def parse_notification_settings(html: str) -> list[dict]:
    s = _soup(html)
    form = s.find("form", action="/user/subscriptions") or s
    out = []
    for group in form.select(".form-group--switches") or [form]:
        head = group.select_one(".form-group__header")
        gname = _txt(head) if head else None
        for box in group.select('input[type=checkbox][name^="subscriptions_form["]'):
            key = re.search(r"\[(.+)\]", box["name"]).group(1)
            label = form.find("label", attrs={"for": box.get("id")}) if box.get("id") else None
            out.append({"group": gname, "key": key, "label": _txt(label) or key,
                        "enabled": box.has_attr("checked")})
    return out


def notification_settings(wb) -> list[dict]:
    return parse_notification_settings(wb.get_html("/user/subscriptions"))


# ── /u/files/uploads: files shared with Support ──────────────────────────


def parse_support_files(html: str) -> dict:
    """Tabs 'Requests' and 'Shared Files'. Each tab: rows of any table, or file links, or empty."""
    s = _soup(html)
    out = {}
    tabs = s.select('[role=tab]')
    for tab in tabs:
        name = _txt(tab)
        key = re.sub(r"\W+", "_", name.lower()).strip("_")
        panel = s.find(id=tab.get("aria-controls")) if tab.get("aria-controls") else None
        items = []
        empty = None
        if panel is not None:
            for table in panel.find_all("table"):
                headers = [_txt(th) for th in table.find_all("th")]
                for tr in table.find_all("tr"):
                    tds = tr.find_all("td")
                    if not tds:
                        continue
                    row = dict(zip(headers, [_txt(td) for td in tds])) if headers else {"text": _txt(tr)}
                    link = tr.find("a", href=True)
                    if link:
                        row["href"] = link["href"]
                    items.append(row)
            if not items:
                for a in panel.find_all("a", href=True):
                    items.append({"name": _txt(a), "href": a["href"]})
            if not items:
                empty = _txt(panel) or None
        out[key] = {"label": name, "items": items, "empty_message": empty}
    return out


def support_files(wb) -> dict:
    return parse_support_files(wb.get_html("/u/files/uploads"))


# ── /u/worker/paid-time-off: paid sick leave ─────────────────────────────


_METRIC_KEYS = {"Accrued YTD": "accrued_ytd", "Total Available": "total_available",
                "Pending": "pending", "Used YTD": "used_ytd"}


def parse_sick_leave(html: str) -> dict:
    """Paid Sick Time Overview.

    companies: one entry per active employer with balances, and per eligible project its
    request link and request history. inactive_companies: the collapsed 'Inactive Companies'
    list (total accrued/used per company and per project).
    """
    s = _soup(html)
    root = s.select_one(".main-content__inner") or s
    inactive_box = None
    for summ in root.find_all("summary"):
        if re.match(r"Inactive Companies", _txt(summ)):
            inactive_box = summ.find_parent("details")
            break
    companies = []
    cur = None
    for el in root.find_all(["h4", "div", "details"]):
        if inactive_box is not None and (el is inactive_box or inactive_box in el.parents):
            continue
        if el.name == "h4":
            cur = {"company": _txt(el), "accrued_ytd": None, "total_available": None, "pending": None,
                   "used_ytd": None, "projects": [], "message": None}
            companies.append(cur)
            continue
        if cur is None:
            continue
        classes = el.get("class") or []
        if el.name == "div" and "metric-block" in classes:
            label = _txt(el.select_one(".metric-block__label"))
            if label in _METRIC_KEYS:
                cur[_METRIC_KEYS[label]] = _hours(_txt(el.select_one(".metric-block__metric")))
        elif el.name == "div" and "card-empty-state" in classes and not el.find_parent("details"):
            msg = el.select_one(".card-empty-state__message")
            cur["message"] = _txt(msg) or _txt(el)
        elif el.name == "details":
            cur["projects"].append(_parse_pto_project(el))
    return {"companies": companies, "inactive_companies": _parse_inactive(inactive_box)}


def _accrued_used(text: str) -> tuple[float | None, float | None]:
    a = re.search(r"Total Accrued:\s*([\d.]+)\s*hrs?", text)
    u = re.search(r"Used:\s*([\d.]+)\s*hrs?", text)
    return (float(a.group(1)) if a else None, float(u.group(1)) if u else None)


def _parse_inactive(box) -> list[dict]:
    if box is None:
        return []
    out = []
    for det in box.select(".accordion__content > details"):
        summ = det.find("summary")
        ps = summ.find_all("p") if summ else []
        accrued, used = _accrued_used(" ".join(_txt(p) for p in ps[1:]))
        projects = []
        for tr in det.select("table tr"):
            tds = tr.find_all("td")
            if len(tds) >= 2:
                pa, pu = _accrued_used(_txt(tds[1]))
                projects.append({"project": _txt(tds[0]), "total_accrued": pa, "used": pu})
        out.append({"company": _txt(ps[0]) if ps else None, "total_accrued": accrued, "used": used,
                    "projects": projects})
    return out


def _parse_pto_project(det) -> dict:
    summary = det.find("summary")
    ps = summary.find_all("p") if summary else []
    name = _txt(ps[0]) if ps else None
    badge = summary.select_one(".badge") if summary else None
    stats = " ".join(_txt(p) for p in ps[1:])
    m_used = re.search(r"Used To-Date:\s*([\d.]+)\s*hrs?", stats)
    m_pend = re.search(r"Pending:\s*([\d.]+)\s*hrs?", stats)
    link = summary.find("a", href=re.compile(r"/paid-time-off/new")) if summary else None
    history = []
    table = det.find("table")
    if table:
        headers = [_txt(th) for th in table.find_all("th")]
        for tr in table.select("tbody tr"):
            cells = [_txt(td) for td in tr.find_all("td")]
            if not cells:
                continue
            row = dict(zip(headers, cells))
            history.append({"date": row.get("Date"), "rate": row.get("Rate"),
                            "hours": _hours(row.get("Hours (per day)", "") + " hrs") if row.get("Hours (per day)") else None,
                            "status": row.get("Status"),
                            "href": (tr.find("a", href=True) or {}).get("href") if tr.find("a", href=True) else None})
    return {
        "project": name,
        "project_id": _id_from(link["href"], "projects") if link else None,
        "status": _txt(badge) if badge else None,
        "used_to_date": float(m_used.group(1)) if m_used else None,
        "pending": float(m_pend.group(1)) if m_pend else None,
        "request_url": link["href"] if link else None,
        "request_note": link.get("data-tippy-content") if link else None,
        "history": history,
    }


def sick_leave(wb, company: str | None = None) -> dict:
    data = parse_sick_leave(wb.get_html("/u/worker/paid-time-off"))
    if company:
        for k in ("companies", "inactive_companies"):
            data[k] = [c for c in data[k] if company.lower() in (c["company"] or "").lower()]
    return data


def parse_sick_leave_form(html: str) -> dict:
    """The 'Submit Sick Time' modal: fields, allowed date range, available hours, policy."""
    s = _soup(html)
    form = s.find("form", action=re.compile(r"/paid-time-off$"))
    if not form:
        raise AccountError("Sick time request form not found")
    loc = form.find("select", attrs={"name": "payable_paid_time_off_request[project_worker_location_id]"})
    fp = form.find(attrs={"data-flatpickr": True})
    cfg = {}
    if fp:
        try:
            cfg = json.loads(fp["data-flatpickr"])
        except ValueError:
            cfg = {}
    date_in = form.find("input", attrs={"name": "payable_paid_time_off_request[date]"})
    hours_in = form.find("input", attrs={"name": "payable_paid_time_off_request[detail_attributes][hours]"})
    rate = form.find("input", attrs={"name": "payable_paid_time_off_request[rate_id]"})
    notes = form.find("textarea", attrs={"name": "payable_paid_time_off_request[notes]"})
    avail = form.select_one(".modal-pto-request__available-time-amount")
    policy = {}
    pol = form.find(id="policy_details") or s.find(id="policy_details")
    if pol:
        for mb in pol.select(".metric-block"):
            policy[_txt(mb.select_one(".metric-block__label"))] = _txt(mb.select_one(".metric-block__metric"))
    proj = form.select_one(".modal-expense__project-name")
    return {
        "action": form["action"],
        "project": _txt(proj) or None,
        "fields": [x["name"] for x in form.find_all(["input", "select", "textarea"])
                   if x.get("name") and x["name"] != "authenticity_token"],
        "work_locations": [{"id": o.get("value"), "label": _txt(o)} for o in (loc.find_all("option") if loc else [])
                           if o.get("value")],
        "rate_id": rate.get("value") if rate else None,
        "date_default": date_in.get("value") if date_in else None,
        "min_date": cfg.get("minDate"),
        "max_date": cfg.get("maxDate"),
        "max_hours": float(hours_in["max"]) if hours_in and hours_in.get("max") else None,
        "available_hours": _hours(_txt(avail)) if avail else None,
        "notes_max_length": int(notes["maxlength"]) if notes and notes.get("maxlength") else None,
        "policy": policy,
    }


def sick_leave_form(wb, project_id: int) -> dict:
    d = parse_sick_leave_form(wb.get_html(f"/u/projects/{project_id}/paid-time-off/new", frame="modal_frame"))
    d["project_id"] = project_id
    return d


def check_sick_request(form: dict, date: str, hours: float) -> list[str]:
    """Problems Wrapbook would reject (or that need attention). Empty list = looks fine."""
    problems = []
    try:
        d = _date.fromisoformat(date)
    except ValueError:
        return [f"Date {date!r} is not YYYY-MM-DD"]
    if form.get("min_date") and d < _date.fromisoformat(form["min_date"]):
        problems.append(f"{date} is before the earliest allowed date {form['min_date']}")
    if form.get("max_date") and d > _date.fromisoformat(form["max_date"]):
        problems.append(f"{date} is after the latest allowed date {form['max_date']}")
    if hours <= 0:
        problems.append("Hours must be more than 0")
    if form.get("max_hours") is not None and hours > form["max_hours"]:
        problems.append(f"Hours {hours} is over the per-day maximum {form['max_hours']}")
    if form.get("available_hours") is not None and hours > form["available_hours"]:
        problems.append(f"Hours {hours} is more than the {form['available_hours']} h available")
    return problems


def sick_leave_request(wb, project_id: int, date: str, hours: float, notes: str = "",
                       location_id: str | None = None, apply: bool = False) -> dict:
    """Fill the Submit Sick Time form. Dry run (FormData only) unless apply=True."""
    form_info = sick_leave_form(wb, project_id)
    problems = check_sick_request(form_info, date, hours)
    if location_id and location_id not in [w["id"] for w in form_info["work_locations"]]:
        raise AccountError(f"Work location {location_id} is not offered. Options: {form_info['work_locations']}")
    if notes and form_info.get("notes_max_length") and len(notes) > form_info["notes_max_length"]:
        raise AccountError(f"Notes are limited to {form_info['notes_max_length']} characters")
    action = f"/u/projects/{project_id}/paid-time-off"
    sel = f'form[action="{action}"]'
    with wb._tab(f"/u/projects/{project_id}/paid-time-off/new") as page:
        if page.locator(sel).count() == 0:
            raise AccountError("Sick time request form not found on the page")
        res = page.evaluate(_JS_FILL_SICK, [sel, date, _num(hours), notes or "", location_id])
        if res.get("error"):
            raise AccountError(res["error"])
        result = {"project_id": project_id, "action": action, "method": "POST",
                  "form_data": [x for x in res["form_data"] if x[0] != "authenticity_token"],
                  "date_value": res["date_value"], "available_hours": form_info["available_hours"],
                  "allowed_dates": [form_info["min_date"], form_info["max_date"]],
                  "policy": form_info["policy"], "problems": problems, "applied": False}
        if apply:
            if problems:
                raise AccountError("Not submitting: " + "; ".join(problems))
            with page.expect_response(lambda r: r.request.method == "POST" and r.url.endswith(action),
                                      timeout=60000) as resp:
                page.locator(f'{sel} button[type=submit]:not(.button--secondary)').filter(has_text="Submit").click()
            result["applied"] = True
            result["response_status"] = resp.value.status
        return result


_JS_FILL_SICK = r"""
([sel, date, hours, notes, loc]) => {
  const form = document.querySelector(sel);
  const set = (name, v) => {
    const el = form.querySelector(`[name="${name}"]`);
    if (!el) return `Field ${name} not found`;
    const fp = el._flatpickr || el.closest('.flatpickr')?._flatpickr;
    if (fp && name.endsWith('[date]')) fp.setDate(v, true, 'Y-m-d'); else el.value = v;
    el.dispatchEvent(new Event('input', {bubbles: true}));
    el.dispatchEvent(new Event('change', {bubbles: true}));
    return null;
  };
  if (loc) { const e = set('payable_paid_time_off_request[project_worker_location_id]', loc); if (e) return {error: e}; }
  for (const [n, v] of [['payable_paid_time_off_request[date]', date],
                        ['payable_paid_time_off_request[detail_attributes][hours]', hours],
                        ['payable_paid_time_off_request[notes]', notes]]) {
    const e = set(n, v); if (e) return {error: e};
  }
  const fd = [...new FormData(form).entries()]
    .map(([k, v]) => [k, v instanceof File ? `<file ${v.name} ${v.size}B>` : v]);
  return {form_data: fd, date_value: form.querySelector('[name="payable_paid_time_off_request[date]"]').value};
}
"""


# ── timecard notes ───────────────────────────────────────────────────────


def parse_notes_drawer(html: str) -> dict:
    """The notes drawer shell: where the list loads from, and whether you can add a note."""
    s = _soup(html)
    frame = s.find("turbo-frame", id=re.compile(r"^notes_payables_submission_\d+"))
    form = s.find("form", action=re.compile(r"/notes$"))
    banner = s.select_one(".drawer__footer .inline-banner__title, .drawer__footer .inline-banner__text")
    return {
        "list_src": frame.get("src") if frame else None,
        "list_frame": frame.get("id") if frame else None,
        "can_add": form is not None,
        "form_action": form["action"] if form else None,
        "form_fields": [x["name"] for x in form.find_all(["input", "textarea"])
                        if x.get("name") and x["name"] != "authenticity_token"] if form else [],
        "read_only_reason": None if form else (_txt(banner) or None),
    }


def parse_notes(html: str) -> list[dict]:
    """The lazily loaded notes list. Wrapbook shows 'No notes to display' when empty.

    The markup of a filled list hasn't been seen yet, so each note-like block is read loosely:
    author (bold/semibold text), time (<time> or a date-looking line) and the rest as the body.
    """
    s = _soup(html)
    root = s.find("turbo-frame") or s
    if "No notes to display" in _txt(root):
        return []
    blocks = root.select('[id^="payables_note_"], [id^="note_"], [class*="payable-note"]:not(form):not([class*="__form"])')
    if not blocks:
        blocks = [c for c in root.find_all(recursive=False)
                  if c.name not in ("turbo-frame",) and "inline-banner" not in " ".join(c.get("class") or [])]
        while len(blocks) == 1 and blocks[0].find_all(recursive=False):
            inner = blocks[0].find_all(recursive=False)
            if len(inner) == 1 or all(x.name in ("div", "li", "article") for x in inner):
                blocks = inner
            else:
                break
    notes = []
    for b in blocks:
        text = _txt(b)
        if not text:
            continue
        author_el = b.select_one("strong, b, [class*=semibold], [class*=author], [class*=name]")
        time_el = b.find("time")
        lines = [l.strip() for l in b.get_text("\n").splitlines() if l.strip()]
        when = (time_el.get("datetime") or _txt(time_el)) if time_el else next(
            (l for l in lines if re.search(r"\b(\d{1,2}:\d{2}\s*[AP]M|[A-Z][a-z]{2} \d{1,2}, \d{4}|ago)\b", l)), None)
        author = _txt(author_el) if author_el else None
        skip = {author, when, _txt(time_el) if time_el else None}
        body_lines = [l for l in lines if l not in skip]
        m = re.search(r"(\d+)$", b.get("id") or "")
        notes.append({"id": int(m.group(1)) if m else None,
                      "author": author, "time": when, "body": "\n".join(body_lines) or text})
    return notes


def parse_notes_count(timecard_html: str) -> int | None:
    """Note count from the timecard page's notes button: 'View notes (N)', or 'Add note' when none."""
    s = _soup(timecard_html)
    link = s.find("a", href=re.compile(r"/notes_drawer$"))
    text = _txt(link) if link else _txt(s)
    m = re.search(r"View notes \((\d+)\)", text)
    if m:
        return int(m.group(1))
    return 0 if link and re.fullmatch(r"Add notes?", text) else None


def timecard_notes(wb, project_id: int, submission_id: int) -> dict:
    base = f"/u/projects/{project_id}/submissions/{submission_id}"
    drawer = parse_notes_drawer(wb.get_html(base + "/notes_drawer", frame="drawer_frame"))
    notes = parse_notes(wb.get_html(drawer["list_src"] or base + "/notes",
                                    frame=drawer["list_frame"] or f"notes_payables_submission_{submission_id}"))
    count = parse_notes_count(wb.get_html(base))
    return {"project_id": project_id, "submission_id": submission_id, "count": count, "notes": notes,
            "can_add": drawer["can_add"], "read_only_reason": drawer["read_only_reason"],
            "form_action": drawer["form_action"], "form_fields": drawer["form_fields"]}


def add_note(wb, project_id: int, submission_id: int, text: str, apply: bool = False) -> dict:
    """Type a note into the timecard's notes form. Dry run (FormData only) unless apply=True."""
    if not (text or "").strip():
        raise AccountError("Note text is empty")
    base = f"/u/projects/{project_id}/submissions/{submission_id}"
    action = base + "/notes"
    sel = f'form[action="{action}"]'
    with wb._tab(base + "/notes_drawer") as page:
        if page.locator(sel).count() == 0:
            banner = page.evaluate("() => [...document.querySelectorAll('.inline-banner__title')].map(e => e.innerText.trim())")
            raise AccountError("Notes can't be added to this timecard" + (f": {banner[0]}" if banner else ""))
        box = page.locator(f'{sel} textarea[name="payables_note[body]"]')
        box.fill(text)
        fd = page.evaluate(
            "sel => [...new FormData(document.querySelector(sel)).entries()]", sel)
        result = {"project_id": project_id, "submission_id": submission_id, "action": action, "method": "POST",
                  "form_data": [x for x in fd if x[0] != "authenticity_token"], "applied": False}
        if apply:
            with page.expect_response(lambda r: r.request.method == "POST" and r.url.endswith(action),
                                      timeout=60000) as resp:
                page.locator(f"{sel} button[type=submit]").click()
            result["applied"] = True
            result["response_status"] = resp.value.status
        return result


# ── project contacts ─────────────────────────────────────────────────────


def parse_project_contacts(html: str) -> dict:
    """Project dashboard Actions menu: 'Email project contact' (mailto) and 'Request to add an agent'."""
    s = _soup(html)
    contacts = []
    for a in s.find_all("a", href=re.compile(r"^mailto:", re.I)):
        email = a["href"].split(":", 1)[1].split("?")[0]
        if email and email not in [c["email"] for c in contacts]:
            contacts.append({"role": _txt(a) or "Email", "email": email})
    agent = s.find("a", href=re.compile(r"/representation_request/new$"))
    return {"contacts": contacts, "agent_request_url": agent["href"] if agent else None}


def parse_agent_request_form(html: str) -> dict:
    s = _soup(html)
    form = s.find("form", action=re.compile(r"/representation_request$"))
    if not form:
        return {}
    return {"action": form["action"],
            "fields": [x["name"] for x in form.find_all(["input", "select", "textarea"])
                       if x.get("name") and x["name"] != "authenticity_token"]}


def project_contacts(wb, project_id: int) -> dict:
    details_html = wb.get_html(f"/u/projects/{project_id}/details")
    d = parse_project_contacts(details_html)
    d["project_id"] = project_id
    d["title"] = parse.parse_project_details(details_html).get("title")
    if d["agent_request_url"]:
        try:
            d["agent_request_form"] = parse_agent_request_form(wb.get_html(d["agent_request_url"], frame="modal_frame"))
        except WrapbookError:
            d["agent_request_form"] = {}
    return d


def _num(v: float) -> str:
    return ("%f" % v).rstrip("0").rstrip(".")
