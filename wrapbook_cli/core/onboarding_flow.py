"""Worker onboarding wizard (/u/worker-onboarding/w/<id>/...): Personal details → Startwork → Payments → Review.

Only "confirm personal details as they are" is automated. E-signing startwork documents and the final
attestation are left to the worker in Wrapbook.
"""

from __future__ import annotations

import re

from bs4 import BeautifulSoup

from wrapbook_cli.core.parse import _txt

BASE = "/u/worker-onboarding/w/{wid}/"


def steps(html: str) -> list[dict]:
    s = BeautifulSoup(html, "lxml")
    out = []
    for a in s.find_all("a", href=re.compile(r"^/u/worker-onboarding/w/\d+/")):
        label = _txt(a)
        if re.match(r"\d+\.", label) and all(o["href"] != a["href"] for o in out):
            out.append({"step": label, "href": a["href"]})
    return out


def current(wb, wid: int) -> dict:
    """Where the wizard is: Wrapbook redirects any later step back to the first unfinished one."""
    page = wb._anchor_page()
    r = page.evaluate("u => fetch(u, {headers: {Accept: 'text/html'}}).then(async r => ({u: r.url, t: await r.text()}))",
                      BASE.format(wid=wid) + "review")
    s = BeautifulSoup(r["t"], "lxml")
    for t in s(["script", "style", "svg"]):
        t.decompose()
    main = s.find("main") or s.body
    return {"wizard_id": wid, "at": r["u"].replace("https://app.wrapbook.com", ""), "steps": steps(r["t"]),
            "text": "\n".join(l.strip() for l in main.get_text("\n").splitlines() if l.strip())[:3000]}


def confirm_personal_details(wb, wid: int, apply: bool = False) -> dict:
    """Submit step 1 exactly as pre-filled (no field changes). Dry run returns field names + fill state only."""
    with wb._tab(BASE.format(wid=wid) + "personal-details/edit") as page:
        form = f'form[action="{BASE.format(wid=wid)}personal-details"]'
        if page.locator(form).count() == 0:
            raise RuntimeError("Personal details form not found (step already done, or the page changed)")
        state = page.evaluate("""sel => {
            const f = document.querySelector(sel);
            const missing = [...f.querySelectorAll('[required]')].filter(e => e.offsetParent !== null && !e.value).map(e => e.name);
            const wt = f.querySelector('input[name="worker[worker_type]"]:checked');
            return {worker_type: wt ? wt.value : null, missing_required: missing,
                    fields: [...new FormData(f).keys()].filter(k => k !== 'authenticity_token').length};
        }""", form)
        result = {"wizard_id": wid, **state, "applied": False}
        if state["missing_required"]:
            raise RuntimeError(f"Required fields are empty: {state['missing_required']}. Fill them in Wrapbook first.")
        if apply:
            with page.expect_navigation(wait_until="load", timeout=60000):
                page.locator(form + ' button[type="submit"]').last.click()
            result["applied"] = True
            result["after_url"] = page.url.replace("https://app.wrapbook.com", "")
            errs = page.evaluate("() => [...document.querySelectorAll('.form-input__error, [role=alert], .flash--error')].map(e => e.innerText.trim()).filter(Boolean)")
            result["errors"] = errs[:10]
        return result
