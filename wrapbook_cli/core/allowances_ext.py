"""Allowances and expenses beyond kit/box fees: per diem, mileage, wardrobe,
car/cell phone/computer/living/meal allowances and "Other" expenses.

Every kind is the same Rails modal form (`payable_<model>[...]`) posted to
`/u/projects/<id>/<route>` with the submit button `payables_submission_id=<sid>`.
Parsers here are pure; `fill_allowance` drives the real form in a Chrome tab and
returns FormData without saving unless ``apply=True``.
"""

from __future__ import annotations

import copy
import json
import os
import re
from datetime import date as _date
from urllib.parse import urlencode

from bs4 import BeautifulSoup

from wrapbook_cli.core.allowances import KitError
from wrapbook_cli.core.parse import money


class AllowanceError(KitError):
    """Invalid allowance input (subclasses KitError so the CLI's error handling covers it)."""


# kind -> route, form model, how the amount is entered, extra query params, attachment rule.
# entry: "units" = Units x Amount per unit; "amount" = single Amount (units fixed at 1);
#        "miles" = Number of miles x the production's mileage rate (computed by Wrapbook).
KINDS: dict[str, dict] = {
    "per-diem": {"route": "meal-per-diems", "model": "payable_meal_per_diem", "entry": "units",
                 "label": "Per diem", "query": {"taxable": "false"}},
    "per-diem-taxable": {"route": "meal-per-diems", "model": "payable_meal_per_diem", "entry": "units",
                         "label": "Per diem (taxable)", "query": {"taxable": "true"}},
    "mileage": {"route": "mileages", "model": "payable_mileage", "entry": "miles", "label": "Mileage",
                "file_required": "mileage log"},
    "wardrobe": {"route": "wardrobes", "model": "payable_wardrobe", "entry": "units",
                 "label": "Wardrobe allowance", "query": {"wardrobe_type": "allowance"}},
    "wardrobe-cleaning": {"route": "wardrobes", "model": "payable_wardrobe", "entry": "units",
                          "label": "Wardrobe cleaning", "query": {"wardrobe_type": "cleaning"}},
    "car": {"route": "car-allowances", "model": "payable_car_allowance", "entry": "units", "label": "Car allowance"},
    "cell-phone": {"route": "cell-phone-allowances", "model": "payable_cell_phone_allowance", "entry": "units",
                   "label": "Cell phone allowance"},
    "computer": {"route": "computer-allowances", "model": "payable_computer_allowance", "entry": "units",
                 "label": "Computer allowance"},
    "living": {"route": "living-allowances", "model": "payable_living_allowance", "entry": "units",
               "label": "Living allowance"},
    "meal": {"route": "meal-allowances", "model": "payable_meal_allowance", "entry": "units",
             "label": "Meal allowance"},
    "expense": {"route": "expenses", "model": "payable_expense", "entry": "amount", "label": "Other expense",
                "file_required": "receipt"},
    "kit": {"route": "kit-rentals", "model": "payable_kit_rental", "entry": "units", "label": "Kit/box fee"},
}

_ALIASES = {
    "per-diems": "per-diem", "meal-per-diem": "per-diem", "meal-per-diems": "per-diem", "perdiem": "per-diem",
    "mileages": "mileage", "miles": "mileage",
    "wardrobes": "wardrobe", "wardrobe-allowance": "wardrobe",
    "car-allowance": "car", "car-allowances": "car",
    "cell": "cell-phone", "phone": "cell-phone", "cell-phone-allowance": "cell-phone",
    "cell-phone-allowances": "cell-phone",
    "computer-allowance": "computer", "computer-allowances": "computer",
    "living-allowance": "living", "living-allowances": "living",
    "meal-allowance": "meal", "meal-allowances": "meal",
    "expenses": "expense", "other": "expense", "other-expense": "expense",
    "kit-rental": "kit", "kit-rentals": "kit", "box": "kit",
}


def resolve_kind(kind: str) -> str:
    """CLI name, alias or Wrapbook route -> a KINDS key."""
    k = (kind or "").strip().lower().replace("_", "-").replace(" ", "-")
    k = _ALIASES.get(k, k)
    if k not in KINDS:
        raise AllowanceError(f"unknown allowance kind {kind!r}; choose from {', '.join(KINDS)}")
    return k


def kind_from_route(route: str, query: dict | None = None) -> str:
    """Wrapbook route (+ taxable/wardrobe_type query) -> KINDS key."""
    query = query or {}
    for k, spec in KINDS.items():
        if spec["route"] != route:
            continue
        q = spec.get("query", {})
        if all(str(query.get(qk, v)) == v for qk, v in q.items()):
            return k
    return resolve_kind(route)


def new_form_path(project_id: int, submission_id: int, week_start: str, kind: str, date: str) -> str:
    spec = KINDS[resolve_kind(kind)]
    q = {"date": date, "end_date": date, "payables_submission_id": submission_id, "start_date": week_start,
         **spec.get("query", {})}
    return f"/u/projects/{project_id}/{spec['route']}/new?{urlencode(q)}"


# ── parsers ──────────────────────────────────────────────────────────────


def _txt(el) -> str:
    return re.sub(r"\s+", " ", el.get_text(" ", strip=True)).strip() if el else ""


def _clean_label(el) -> str:
    if not el:
        return ""
    el = copy.copy(el)
    for x in el.select(".form-input__required, .visually-hidden, button"):
        x.decompose()
    return _txt(el)


def parse_allowance_form(html: str) -> dict:
    """A new/edit allowance modal -> title, action, fields (+ required flags), date bounds, attachments."""
    s = BeautifulSoup(html, "lxml")
    form = s.find("form", class_="modal-expense") or s.find(
        "form", action=re.compile(r"/u/projects/\d+/[a-z-]+(/\d+)?$"))
    if not form:
        return {"found": False}
    action = form.get("action")
    m = re.search(r"/u/projects/(\d+)/([a-z-]+)(?:/(\d+))?$", action or "")
    method = form.find("input", attrs={"name": "_method"})
    fields = []
    model = None
    for el in form.find_all(["input", "select", "textarea"]):
        name = el.get("name")
        if not name or name in ("authenticity_token", "_method") or el.get("type") == "file":
            continue
        mm = re.match(r"(payable_[a-z_]+)\[(.+?)\](?:\[(.+?)\])?(\[\])?$", name)
        if not mm:
            continue
        model = model or mm.group(1)
        if name.endswith("[append_files][]"):
            continue
        key = mm.group(3) if mm.group(2) == "detail_attributes" else mm.group(2)
        label_el = form.find("label", attrs={"for": el.get("id")}) if el.get("id") else None
        f = {
            "name": name,
            "key": key,
            "tag": el.name,
            "type": el.get("type") or el.name,
            "label": _clean_label(label_el) or None,
            "required": bool(label_el and "form-input__label--required" in (label_el.get("class") or [])),
            "disabled": el.has_attr("disabled"),
            "value": el.text.strip() if el.name == "textarea" else el.get("value"),
        }
        if el.name == "select":
            opts = el.find_all("option")
            f["options"] = [{"value": o.get("value"), "text": _txt(o)} for o in opts]
            sel = next((o for o in opts if o.has_attr("selected")), opts[0] if opts else None)
            f["value"] = sel.get("value") if sel else None
        fields.append(f)
    fp = form.find(attrs={"data-flatpickr": True})
    bounds = json.loads(fp["data-flatpickr"]) if fp else {}
    file_inp = form.find("input", attrs={"type": "file"})
    file_label = form.select_one(".file-input__label")
    submit = form.find("button", attrs={"type": "submit", "name": "payables_submission_id"})
    banner = form.select_one(".modal__alert")
    intro = form.select_one(".modal-expense__content > p")
    hint = form.select_one(".form-input__hint a[href]")
    existing = [{"name": _txt(a), "href": a["href"]} for a in form.select(".table-file-input a[href]")]
    rates = None
    mr = form.find(attrs={"data-mileage-rates": True})
    if mr:
        try:
            rates = json.loads(mr["data-mileage-rates"])
        except ValueError:
            rates = None
    return {
        "found": True,
        "title": _txt(s.select_one("#modal-title")) or None,
        "action": action,
        "method": (method.get("value") if method else "post").upper(),
        "project_id": int(m.group(1)) if m else None,
        "route": m.group(2) if m else None,
        "allowance_id": int(m.group(3)) if m and m.group(3) else None,
        "model": model,
        "banner": _txt(banner) or None,
        "description": _txt(intro) or None,
        "date_min": bounds.get("minDate"),
        "date_max": bounds.get("maxDate"),
        "fields": fields,
        "attachments": {
            "name": file_inp.get("name") if file_inp else None,
            "label": _clean_label(file_label) or None,
            "required": bool(file_label and file_label.select_one(".form-input__required")),
            "multiple": bool(file_inp and file_inp.has_attr("multiple")),
            "template": hint["href"] if hint else None,
            "existing": existing,
        } if file_inp else None,
        "mileage_rates": rates,
        "submission_id": int(submit["value"]) if submit and submit.get("value", "").isdigit() else None,
    }


_VIEW_KEYS = {
    "Date of expense": "date", "Amount": "amount", "Daily amount": "amount", "Number of miles": "miles",
    "Mileage rate": "mileage_rate", "Per diem type": "per_diem_type", "Work location": "work_location",
    "Notes": "notes", "List kit items": "items", "Status": "status", "Reason": "reason", "Payment": "payment",
    "Wardrobe type": "wardrobe_type", "Units": "units",
}


def parse_allowance_view(html: str) -> dict:
    """The read-only allowance modal (`/u/projects/<id>/<route>/<aid>`) -> normalised dict.

    Unknown label/value pairs are kept in ``fields``.
    """
    s = BeautifulSoup(html, "lxml")
    for t in s(["script", "style", "svg"]):
        t.decompose()
    title = _txt(s.select_one("#modal-title"))
    out = {"title": title or None, "type": re.sub(r"^View\s+", "", title) if title else None,
           "fields": {}, "attachments": [], "paystub": None, "edit_url": None, "delete_url": None}
    for k in set(_VIEW_KEYS.values()):
        out.setdefault(k, None)
    for table in s.find_all("table"):
        ths, tds = table.find_all("th"), table.find_all("td")
        for th, td in zip(ths, tds):
            label = _txt(th)
            links = [a for a in td.find_all("a", href=True)]
            hint = td.find("p", class_="form-input__hint")
            if hint:
                for x in hint.select(".visually-hidden"):
                    x.decompose()
                split = _txt(hint)
                hint.decompose()
                nt = re.search(r"\$([\d,.]+)\s*non-taxable", split)
                tx = re.search(r"\$([\d,.]+)\s*taxable", re.sub(r"\$[\d,.]+\s*non-taxable", "", split))
                out["non_taxable"] = money(nt.group(0)) if nt else None
                out["taxable_amount"] = money(tx.group(0)) if tx else None
            value = _txt(td)
            out["fields"][label] = value
            if re.search(r"attach|receipt|log", label, re.I) and links:
                out["attachments"] += [{"name": _txt(a), "href": a["href"]} for a in links]
                continue
            key = _VIEW_KEYS.get(label)
            if key == "payment" and links:
                out["paystub"] = links[0]["href"]
            if key:
                out[key] = value or None
    if out["amount"] is not None:
        out["amount"] = money(out["amount"])
    if out["miles"]:
        m = re.search(r"[\d.]+", out["miles"].replace(",", ""))
        out["miles"] = float(m.group(0)) if m else None
    if out["mileage_rate"]:
        m = re.search(r"([\d.]+)\s*cents", out["mileage_rate"])
        out["mileage_rate_per_mile"] = round(float(m.group(1)) / 100, 4) if m else None
    total = s.select_one(".modal-expense__amt")
    out["total"] = money(_txt(total)) if total else None
    for a in s.find_all("a", href=True):
        if _txt(a) == "Edit" and a["href"].endswith("/edit"):
            out["edit_url"] = a["href"]
    for f in s.find_all("form", action=True):
        mth = f.find("input", attrs={"name": "_method"})
        if mth and mth.get("value") == "delete":
            out["delete_url"] = f["action"]
    if not out["delete_url"]:
        a = s.find("a", attrs={"data-turbo-method": "delete"}, href=True)
        if a:
            out["delete_url"] = a["href"]
    out["editable"] = bool(out["edit_url"])
    return out


def allowance_ref(href: str) -> dict | None:
    """'/u/projects/1/expenses/5/edit' -> {project_id, route, allowance_id, kind}."""
    m = re.search(r"/u/projects/(\d+)/([a-z-]+)/(\d+)", href or "")
    if not m:
        return None
    route = m.group(2)
    known = {spec["route"] for spec in KINDS.values()}
    return {"project_id": int(m.group(1)), "route": route, "allowance_id": int(m.group(3)),
            "kind": kind_from_route(route) if route in known else None}


# ── validation ───────────────────────────────────────────────────────────


def _positive(v, what):
    if v is None:
        return None
    try:
        v = float(v)
    except (TypeError, ValueError):
        raise AllowanceError(f"{what} must be a number, got {v!r}")
    if v <= 0:
        raise AllowanceError(f"{what} must be positive")
    return v


def build_allowance(kind: str, date: str, units: float | None = None, amount: float | None = None,
                    miles: float | None = None, notes: str | None = None, files: list[str] | None = None,
                    location: str | None = None, week_start: str | None = None,
                    allow_missing_files: bool = False) -> dict:
    """Validate one allowance/expense and return the values for Wrapbook's form.

    ``amount`` is the amount per unit (the whole amount for ``expense``); ``units`` is
    usually days. Mileage takes ``miles``; Wrapbook applies the production's rate.
    Mileage needs a mileage log and ``expense`` needs a receipt (Wrapbook marks both
    required); ``allow_missing_files`` downgrades that to a warning for previews.
    """
    k = resolve_kind(kind)
    spec = KINDS[k]
    try:
        d = _date.fromisoformat(date)
    except (TypeError, ValueError):
        raise AllowanceError(f"date must be YYYY-MM-DD, got {date!r}")
    if week_start:
        ws = _date.fromisoformat(week_start)
        if not 0 <= (d - ws).days <= 6:
            raise AllowanceError(f"{date} is outside this timecard's week ({week_start} + 6 days)")
    warnings = []
    out = {"kind": k, "label": spec["label"], "route": spec["route"], "model": spec["model"], "date": date,
           "notes": (notes or "").strip(), "location": location, "warnings": warnings}
    if spec["entry"] == "miles":
        m = _positive(miles, "--miles")
        if m is None:
            raise AllowanceError("mileage needs --miles")
        if units is not None or amount is not None:
            raise AllowanceError("mileage takes --miles only; Wrapbook applies the production's mileage rate")
        if out["notes"]:
            warnings.append("The mileage form has no notes field; --notes is ignored.")
            out["notes"] = ""
        out.update(miles=round(m, 2), units=None, unit_amount=None, total=None)
    elif spec["entry"] == "amount":
        a = _positive(amount, "--amount")
        if a is None:
            raise AllowanceError(f"{k} needs --amount")
        if units not in (None, 1, 1.0):
            raise AllowanceError(f"{k} has a single Amount; Wrapbook fixes units at 1")
        out.update(miles=None, units=1, unit_amount=round(a, 2), total=round(a, 2))
    else:
        u = _positive(1 if units is None else units, "--units")
        if u != int(u):
            raise AllowanceError("--units must be a whole number (Wrapbook's Units field steps by 1)")
        a = _positive(amount, "--amount")
        if a is None:
            raise AllowanceError(f"{k} needs --amount (amount per unit)")
        out.update(miles=None, units=int(u), unit_amount=round(a, 2), total=round(a * int(u), 2))
    files = [os.path.abspath(p) for p in (files or [])]
    for p in files:
        if not os.path.isfile(p):
            raise AllowanceError(f"attachment not found: {p}")
    out["files"] = files
    need = spec.get("file_required")
    if need and not files:
        msg = f"Wrapbook requires a {need} for {spec['label'].lower()}; attach it with --file"
        if not allow_missing_files:
            raise AllowanceError(msg)
        warnings.append(msg + " before saving.")
    if k == "kit" and not out["notes"] and not files:
        raise AllowanceError("give the kit list (--notes) or attach an inventory file (--file)")
    return out


# ── reads (live) ─────────────────────────────────────────────────────────


def new_form(wb, project_id: int, submission_id: int, week_start: str, kind: str, date: str) -> dict:
    d = parse_allowance_form(wb.get_html(new_form_path(project_id, submission_id, week_start, kind, date),
                                         frame="modal_frame"))
    d["kind"] = resolve_kind(kind)
    return d


def show(wb, project_id: int, kind: str, allowance_id: int) -> dict:
    route = KINDS[resolve_kind(kind)]["route"]
    d = parse_allowance_view(wb.get_html(f"/u/projects/{project_id}/{route}/{allowance_id}", frame="modal_frame"))
    d.update({"project_id": project_id, "route": route, "allowance_id": allowance_id,
              "kind": resolve_kind(kind)})
    return d


def list_on_timecard(wb, project_id: int, submission_id: int) -> list[dict]:
    """Every allowance row on a timecard, merged with the details from its view modal."""
    from wrapbook_cli.core import projects

    out = []
    for row in projects.timecard(wb, project_id, submission_id)["allowances"]:
        ref = allowance_ref(row.get("href") or "")
        item = {"row": row, **(ref or {})}
        if ref and ref["route"] in {s["route"] for s in KINDS.values()}:
            view = parse_allowance_view(wb.get_html(
                f"/u/projects/{ref['project_id']}/{ref['route']}/{ref['allowance_id']}", frame="modal_frame"))
            item.update(view)
            if ref["route"] == "meal-per-diems" and view.get("taxable_amount"):
                item["kind"] = "per-diem-taxable"
            if ref["route"] == "wardrobes" and "clean" in (row.get("type") or "").lower():
                item["kind"] = "wardrobe-cleaning"
        item.setdefault("type", row.get("type"))
        if item.get("total") is None:
            item["total"] = row.get("total")
        out.append(item)
    return out


# ── write path (real form in a tab) ──────────────────────────────────────


_JS_FILL = r"""
([action, model, v]) => {
  const form = document.querySelector(`form[action="${action}"]`);
  if (!form) return {error: 'form not found'};
  const q = n => form.querySelector(`[name="${model}${n}"]`);
  const fire = el => ['input', 'keyup', 'change'].forEach(t => el.dispatchEvent(new Event(t, {bubbles: true})));
  if (v.location) {
    const sel = q('[project_worker_location_id]');
    if (!sel) return {error: 'work location select not found'};
    const opt = [...sel.options].find(o => o.value === String(v.location) ||
      o.text.trim().toLowerCase().includes(String(v.location).toLowerCase()));
    if (!opt) return {error: `work location ${v.location} not offered; options: ` +
      [...sel.options].map(o => `${o.value}=${o.text.trim()}`).join(', ')};
    if (sel.tomselect) sel.tomselect.setValue(opt.value); else sel.value = opt.value;
    fire(sel);
  }
  const dateEl = q('[date]');
  if (!dateEl) return {error: 'date field not found'};
  const fp = dateEl._flatpickr || dateEl.closest('.flatpickr')?._flatpickr;
  if (fp) fp.setDate(v.date, true, 'Y-m-d'); else dateEl.value = v.date;
  fire(dateEl);
  if (dateEl.value !== v.date) return {error: `Wrapbook rejected date ${v.date} (field shows '${dateEl.value}')`};
  return {ok: true};
}
"""

_JS_READ = r"""
([action, model]) => {
  const form = document.querySelector(`form[action="${action}"]`);
  const fd = [...new FormData(form).entries()]
    .filter(([k]) => k !== 'authenticity_token')
    .map(([k, v]) => [k, v instanceof File ? (v.name ? `<file ${v.name} ${v.size}B>` : '') : v])
    .filter(([k, v]) => !(k.endsWith('[append_files][]') && v === ''));
  const val = n => form.querySelector(`[name="${model}${n}"]`)?.value ?? null;
  const disp = form.querySelector('[data-expense-target="amountTotalDisplay"]');
  const errors = [...form.querySelectorAll('.form-input__error, .form-input--error .form-input__hint, [role=alert]')]
    .map(e => e.innerText.trim()).filter(Boolean);
  return {form_data: fd, total_display: disp ? disp.innerText.trim() : null,
          mileage_rate: val('[detail_attributes][mileage_rate]'), mileage_amount: val('[amount]'),
          location: val('[project_worker_location_id]'), errors};
}
"""


def fill_allowance(wb, project_id: int, submission_id: int, week_start: str, kind: str, values: dict,
                   files: list[str] | None = None, apply: bool = False) -> dict:
    """Fill Wrapbook's own new-allowance form in a tab and return its FormData.

    ``values`` comes from ``build_allowance``. Nothing is saved unless ``apply=True``,
    which clicks the modal's Save button.
    """
    from playwright.sync_api import TimeoutError as PlaywrightTimeout

    from wrapbook_cli.utils.wrapbook_backend import WrapbookError, _num

    k = resolve_kind(kind)
    spec = KINDS[k]
    model = spec["model"]
    action = f"/u/projects/{project_id}/{spec['route']}"
    files = files if files is not None else values.get("files") or []
    state = {"submitted": False}

    def _run(page):
        form = page.locator(f'form[action="{action}"]')
        if form.count() == 0:
            raise WrapbookError(f"{spec['label']} form not found. Is it enabled on this project?")
        res = page.evaluate(_JS_FILL, [action, model, {"date": values["date"], "location": values.get("location")}])
        if res.get("error"):
            raise WrapbookError(res["error"])
        if spec["entry"] == "miles":
            el = form.locator(f'[name="{model}[detail_attributes][mileage_count]"]')
            el.fill(_num(values["miles"]))
            el.dispatch_event("keyup")
        else:
            if spec["entry"] == "units":
                form.locator(f'[name="{model}[units]"]').fill(_num(values["units"]))
            form.locator(f'[name="{model}[unit_amount]"]').fill(_num(values["unit_amount"]))
        notes = form.locator(f'[name="{model}[notes]"]')
        if notes.count():
            notes.fill(values.get("notes") or "")
        if files:
            form.locator(f'input[type=file][name="{model}[append_files][]"]').set_input_files(files)
        read = page.evaluate(_JS_READ, [action, model])
        fd = dict((a, b) for a, b in read["form_data"] if not a.endswith("[]"))
        if fd.get(f"{model}[date]") != values["date"]:
            raise WrapbookError(f"date did not stick: {fd.get(f'{model}[date]')!r}")
        result = {"kind": k, "form_action": action, "method": "POST", "form_data": read["form_data"],
                  "total_display": read["total_display"], "location_id": read["location"], "applied": False}
        if spec["entry"] == "miles":
            result["mileage_rate"] = read["mileage_rate"]
            result["mileage_amount"] = money(read["mileage_amount"])
        if apply:
            btn = form.locator('button[type=submit][name="payables_submission_id"]')
            state["submitted"] = True
            btn.click()
            page.wait_for_load_state("networkidle", timeout=120000)
            page.wait_for_timeout(1000)
            after = page.evaluate(
                """([action]) => { const f = document.querySelector(`form[action="${action}"]`);
                     return {url: location.href, still_open: !!(f && f.closest('dialog')?.open),
                       errors: f ? [...f.querySelectorAll('.form-input__error')].map(e => e.innerText.trim())
                                     .filter(Boolean) : []}; }""", [action])
            if after["errors"]:
                raise WrapbookError("Wrapbook rejected the allowance: " + "; ".join(after["errors"]))
            result.update(applied=True, after_url=after["url"])
        return result

    path = new_form_path(project_id, submission_id, week_start, k, values["date"])
    for attempt in range(3):
        try:
            with wb._tab(path) as page:
                return _run(page)
        except PlaywrightTimeout as e:
            # Retry only page loads; never re-run once Save has been clicked.
            if state["submitted"]:
                raise WrapbookError("Save was clicked but Wrapbook did not answer in time. Check the timecard "
                                    "(`allowance list`) before trying again, or it may be added twice.") from e
            if attempt == 2:
                raise WrapbookError(f"Wrapbook did not load the form in time: {path}") from e
