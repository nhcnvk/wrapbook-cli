"""Backend: the real Wrapbook web app, driven through a dedicated Chrome over CDP.

Wrapbook has no public API. The worker UI is Rails + Hotwire behind Cloudflare
bot management, and Auth0 forces MFA on every new login, so plain HTTP clients
can't hold a session. Instead the user logs in once in a dedicated Chrome
profile, and this module talks to that Chrome:

- reads are same-origin fetch() calls made inside a logged-in page;
- writes fill Wrapbook's real form in a tab, so Wrapbook's own JavaScript
  (flatpickr, Stimulus dirty tracking, Active Storage uploads) runs as it would
  for a person. A dry run reads back the exact FormData and closes the tab.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import time
import urllib.request
from contextlib import contextmanager
from pathlib import Path

BASE = "https://app.wrapbook.com"
CDP_URL = os.environ.get("WRAPBOOK_CDP_URL", "http://127.0.0.1:9741")
PROFILE_DIR = Path(os.environ.get("WRAPBOOK_CHROME_PROFILE", str(Path.home() / ".config" / "wrapbook-chrome")))

LOGIN_HINT = (
    "Wrapbook session is not logged in. Open the dedicated Wrapbook Chrome "
    "(`wrapbook-cli browser start` on a desktop session), log in with MFA, "
    "then retry."
)


class WrapbookError(RuntimeError):
    pass


class AuthError(WrapbookError):
    pass


class BrowserNotRunning(WrapbookError):
    pass


# ── Chrome process management ────────────────────────────────────────────


def find_chrome() -> str:
    for name in ("google-chrome", "google-chrome-stable", "chromium", "chromium-browser"):
        path = shutil.which(name)
        if path:
            return path
    for path in ("/opt/google/chrome/chrome", "/opt/pw-browsers/chromium"):
        if os.path.exists(path):
            return path
    raise WrapbookError(
        "Chrome not found. Install Google Chrome (https://www.google.com/chrome/) "
        "or set PATH so `google-chrome` resolves."
    )


def cdp_version(timeout: float = 2.0) -> dict | None:
    try:
        with urllib.request.urlopen(CDP_URL + "/json/version", timeout=timeout) as r:
            return json.loads(r.read())
    except Exception:
        return None


def start_browser(headless: bool = False, display: str | None = None, wait: float = 20.0) -> dict:
    """Launch the dedicated Wrapbook Chrome with CDP, unless it's already up."""
    info = cdp_version()
    if info:
        return {"started": False, "already_running": True, "browser": info.get("Browser"), "cdp": CDP_URL}
    port = CDP_URL.rsplit(":", 1)[-1]
    PROFILE_DIR.mkdir(parents=True, exist_ok=True)
    args = [
        find_chrome(),
        f"--user-data-dir={PROFILE_DIR}",
        f"--remote-debugging-port={port}",
        "--remote-debugging-address=127.0.0.1",
        "--no-first-run",
        "--no-default-browser-check",
        "--password-store=basic",
        "--class=WrapbookChrome",
    ]
    env = dict(os.environ)
    if headless:
        args.append("--headless=new")
    else:
        env["DISPLAY"] = display or env.get("DISPLAY") or os.environ.get("WRAPBOOK_DISPLAY", "")
        if not env["DISPLAY"] and os.name == "posix" and not os.uname().sysname == "Darwin":
            raise WrapbookError("No X display for the login window. Pass --display (e.g. :10 for an xrdp/VNC "
                                "session), set WRAPBOOK_DISPLAY, or use --headless once already logged in.")
        env.setdefault("XAUTHORITY", str(Path.home() / ".Xauthority"))
    args.append(BASE + "/u/projects")
    subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     stdin=subprocess.DEVNULL, start_new_session=True)
    deadline = time.time() + wait
    while time.time() < deadline:
        info = cdp_version()
        if info:
            return {"started": True, "headless": headless, "browser": info.get("Browser"), "cdp": CDP_URL}
        time.sleep(0.5)
    raise WrapbookError(f"Chrome did not open CDP on {CDP_URL} within {wait:.0f}s")


# ── Session over CDP ─────────────────────────────────────────────────────


def _is_login_url(url: str) -> bool:
    return "login.wrapbook.com" in url or url.rstrip("/").endswith("/login") or "/auth/auth0" in url


class Wrapbook:
    """A connection to the dedicated Chrome. Use as a context manager."""

    def __init__(self):
        self._pw = None
        self.browser = None
        self.context = None
        self._anchor = None

    def __enter__(self) -> "Wrapbook":
        if not cdp_version():
            raise BrowserNotRunning(
                f"The dedicated Wrapbook Chrome is not running on {CDP_URL}. "
                "Start it with `wrapbook-cli browser start`."
            )
        from playwright.sync_api import sync_playwright

        self._pw = sync_playwright().start()
        self.browser = self._pw.chromium.connect_over_cdp(CDP_URL)
        self.context = self.browser.contexts[0] if self.browser.contexts else self.browser.new_context()
        return self

    def __exit__(self, *exc):
        # Close our own tab, then disconnect (closing a CDP-connected browser object does not kill Chrome).
        try:
            if self._anchor is not None and not self._anchor.is_closed():
                self._anchor.close(run_before_unload=False)
        except Exception:
            pass
        try:
            if self._pw:
                self._pw.stop()
        finally:
            self._pw = None

    # Reads ---------------------------------------------------------------

    def _anchor_page(self):
        """A tab owned by this connection for same-origin reads (never a tab someone else may close)."""
        if self._anchor is not None and not self._anchor.is_closed():
            return self._anchor
        pg = self.context.new_page()
        # A light same-origin page is enough for fetch(); /u/files/uploads is small and always present.
        pg.goto(BASE + "/u/files/uploads", wait_until="domcontentloaded")
        if _is_login_url(pg.url):
            pg.close(run_before_unload=False)
            raise AuthError(LOGIN_HINT)
        self._anchor = pg
        return pg

    def get_html(self, path: str, frame: str | None = None) -> str:
        page = self._anchor_page()
        headers = {"Accept": "text/html"}
        if frame:
            headers["Turbo-Frame"] = frame
        res = page.evaluate(
            """([u, h]) => fetch(u, {headers: h, credentials: 'same-origin'})
                 .then(async r => ({status: r.status, url: r.url, text: await r.text()}))""",
            [path, headers],
        )
        if _is_login_url(res["url"]):
            raise AuthError(LOGIN_HINT)
        if res["status"] >= 400:
            raise WrapbookError(f"GET {path} -> HTTP {res['status']}")
        return res["text"]

    def get_bytes(self, path: str) -> bytes:
        page = self._anchor_page()
        data = page.evaluate(
            """u => fetch(u, {credentials: 'same-origin'}).then(async r => {
                 if (!r.ok) throw new Error('HTTP ' + r.status);
                 const b = new Uint8Array(await r.arrayBuffer());
                 let s = ''; for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
                 return btoa(s); })""",
            path,
        )
        import base64

        return base64.b64decode(data)

    def status(self) -> dict:
        page = self._anchor_page()
        html = self.get_html("/u/projects")
        return {"logged_in": True, "anchor_url": page.url, "projects_page_bytes": len(html)}

    # Writes --------------------------------------------------------------

    @contextmanager
    def _tab(self, path: str):
        page = self.context.new_page()
        try:
            # "load" means Stimulus/flatpickr have run; networkidle is best-effort (busy pages never go idle).
            page.goto(BASE + path, wait_until="load", timeout=60000)
            try:
                page.wait_for_load_state("networkidle", timeout=8000)
            except Exception:
                pass
            if _is_login_url(page.url):
                raise AuthError(LOGIN_HINT)
            yield page
        finally:
            page.close(run_before_unload=False)

    def fill_timecard(self, project_id: int, submission_id: int, days: list[dict], apply: bool = False) -> dict:
        """Fill days on a draft timecard form. Dry run unless apply=True (then clicks Save).

        Each day: {"date": "YYYY-MM-DD", "fields": {localized_*: "h:mmAM"|""}}.
        """
        with self._tab(f"/u/projects/{project_id}/submissions/{submission_id}/edit") as page:
            result = page.evaluate(_JS_FILL_TIMECARD, days)
            if result.get("error"):
                raise WrapbookError(result["error"])
            result["applied"] = False
            if apply:
                with page.expect_navigation(wait_until="networkidle", timeout=60000):
                    page.click('[data-tracking-id="timecard.worker-save"]')
                result["applied"] = True
                result["after_url"] = page.url
                result["flash"] = page.evaluate(
                    "() => [...document.querySelectorAll('#flash-alerts, .flash, [role=alert]')].map(e => e.innerText.trim()).filter(Boolean)")
            return result

    def add_kit_rental(self, project_id: int, submission_id: int, week_start: str, date: str,
                       units: float, unit_amount: float, notes: str, files: list[str] | None = None,
                       apply: bool = False) -> dict:
        qs = (f"date={date}&end_date={date}&payables_submission_id={submission_id}&start_date={week_start}")
        with self._tab(f"/u/projects/{project_id}/kit-rentals/new?{qs}") as page:
            form = page.locator(f'form[action="/u/projects/{project_id}/kit-rentals"]')
            if form.count() == 0:
                raise WrapbookError("Kit/box fee form not found. Is the kit/box fee enabled on this project?")
            form.locator('[name="payable_kit_rental[units]"]').fill(_num(units))
            form.locator('[name="payable_kit_rental[unit_amount]"]').fill(_num(unit_amount))
            form.locator('[name="payable_kit_rental[notes]"]').fill(notes or "")
            date_input = form.locator('[name="payable_kit_rental[date]"]')
            page.evaluate(
                """([sel, v]) => { const el = document.querySelector(sel);
                     const fp = el._flatpickr || el.closest('.flatpickr')?._flatpickr;
                     if (fp) fp.setDate(v, true, 'Y-m-d'); else el.value = v;
                     el.dispatchEvent(new Event('change', {bubbles: true})); }""",
                ['[name="payable_kit_rental[date]"]', date],
            )
            if files:
                form.locator('input[type=file][name="payable_kit_rental[append_files][]"]').set_input_files(files)
            fd = page.evaluate(
                """sel => [...new FormData(document.querySelector(sel)).entries()]
                     .map(([k, v]) => [k, v instanceof File ? `<file ${v.name} ${v.size}B>` : v])""",
                f'form[action="/u/projects/{project_id}/kit-rentals"]',
            )
            result = {"form_data": [x for x in fd if x[0] != "authenticity_token"],
                      "date_value": date_input.input_value(), "applied": False}
            if apply:
                with page.expect_navigation(wait_until="networkidle", timeout=120000):
                    form.locator('button[type=submit][name="payables_submission_id"]').click()
                result["applied"] = True
                result["after_url"] = page.url
            return result

    def discover_submit(self, project_id: int, submission_id: int, confirm: bool = False) -> dict:
        """Find the submit/attestation controls on a timecard. Clicks them only with confirm=True."""
        with self._tab(f"/u/projects/{project_id}/submissions/{submission_id}") as page:
            found = page.evaluate(_JS_DISCOVER_SUBMIT)
            found["submitted"] = False
            if confirm:
                if not found["submit_buttons"]:
                    raise WrapbookError("No Submit control found on this timecard (is it still a draft with entries?)")
                for sel in found["attestation_selectors"]:
                    page.check(sel)
                with page.expect_navigation(wait_until="networkidle", timeout=60000):
                    page.click(found["submit_buttons"][0]["selector"])
                found["submitted"] = True
                found["after_url"] = page.url
            return found

    def create_timecard(self, project_id: int, start_date: str, apply: bool = False) -> dict:
        with self._tab(f"/u/projects/{project_id}/submissions/new") as page:
            sel = page.locator('form[action$="/submissions"] select[name="start_date"]')
            if sel.count() == 0:
                raise WrapbookError("No 'new timecard' form on this project")
            options = sel.evaluate("s => [...s.options].map(o => [o.value, o.text])")
            if start_date not in [o[0] for o in options]:
                raise WrapbookError(f"Week starting {start_date} is not open. Open weeks: {options}")
            sel.select_option(start_date)
            result = {"start_date": start_date, "options": options, "applied": False}
            if apply:
                with page.expect_navigation(wait_until="networkidle", timeout=60000):
                    page.locator('form[action$="/submissions"] button[type=submit]').last.click()
                result["applied"] = True
                result["after_url"] = page.url
            return result


def num(v: float) -> str:
    return _num(v)


def _num(v: float) -> str:
    return ("%f" % v).rstrip("0").rstrip(".")


_JS_FILL_TIMECARD = r"""
(days) => {
  const form = document.querySelector('form[id^="form_payables_submission_"]');
  if (!form) return {error: 'Timecard edit form not found (timecard is not a draft, or the page changed)'};
  const dateInputs = [...form.querySelectorAll('input[name$="[date]"][name^="payables_submission[shifts_attributes]"]')];
  const byDate = Object.fromEntries(dateInputs.map(i => [i.value, i.name.match(/\[(\d+)\]\[date\]/)[1]]));
  const touched = [];
  for (const d of days) {
    const idx = byDate[d.date];
    if (idx === undefined) return {error: `Date ${d.date} is not on this timecard (week has ${Object.keys(byDate).join(', ')})`};
    touched.push(idx);
    for (const [field, value] of Object.entries(d.fields)) {
      const el = form.querySelector(`[name="payables_submission[shifts_attributes][${idx}][detail_attributes][${field}]"]`);
      if (!el) return {error: `Field ${field} not found for ${d.date}`};
      const fp = el._flatpickr || el.closest('.flatpickr')?._flatpickr;
      if (value === '' || value === null) { if (fp) fp.clear(); else el.value = ''; }
      else if (fp) fp.setDate(value, true, 'h:iK'); else el.value = value;
      el.dispatchEvent(new Event('input', {bubbles: true}));
      el.dispatchEvent(new Event('change', {bubbles: true}));
      if ((el.value || '') !== (value || '')) return {error: `Wrapbook rejected ${field}=${value} on ${d.date} (field shows '${el.value}')`};
    }
  }
  const fd = [...new FormData(form).entries()]
    .filter(([k]) => k !== 'authenticity_token')
    .filter(([k]) => !k.includes('shifts_attributes') || touched.some(i => k.includes(`[shifts_attributes][${i}]`)));
  return {form_action: form.getAttribute('action'), method: 'PATCH', form_data: fd,
          dates: days.map(d => d.date)};
}
"""

_JS_DISCOVER_SUBMIT = r"""
() => {
  const cssPath = el => {
    if (el.id) return '#' + CSS.escape(el.id);
    const parts = [];
    while (el && el.nodeType === 1 && parts.length < 6) {
      let p = el.tagName.toLowerCase();
      const sib = el.parentElement ? [...el.parentElement.children].filter(c => c.tagName === el.tagName) : [];
      if (sib.length > 1) p += `:nth-of-type(${sib.indexOf(el) + 1})`;
      parts.unshift(p); el = el.parentElement;
      if (el && el.id) { parts.unshift('#' + CSS.escape(el.id)); break; }
    }
    return parts.join(' > ');
  };
  const main = document.querySelector('main') || document.body;
  const submit_buttons = [...main.querySelectorAll('button, input[type=submit], a')]
    .filter(b => /\bsubmit\b/i.test(b.innerText || b.value || '') && !/log ?out/i.test(b.innerText || ''))
    .map(b => ({text: (b.innerText || b.value || '').trim(), selector: cssPath(b),
                form_action: b.form ? b.form.getAttribute('action') : (b.getAttribute('href') || null)}));
  const boxes = [...main.querySelectorAll('input[type=checkbox]')]
    .filter(c => /attest|certif|accurate|true and correct|agree/i.test((c.closest('label')?.innerText || '') + ' ' + c.name));
  return {submit_buttons, attestation_selectors: boxes.map(cssPath),
          attestation_text: boxes.map(c => (c.closest('label')?.innerText || '').trim())};
}
"""
