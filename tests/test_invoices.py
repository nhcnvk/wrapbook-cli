"""Contractor invoices, PCards and agent requests.

Unit tests use synthetic markup shaped like Wrapbook's pages (no real data). The E2E
tests run against the live, logged-in Chrome with no skips: they read the real
contractor project and do dry-run form fills, then re-read to prove nothing changed.
No test ever sends a write to Wrapbook; --apply is only exercised against stubs.
"""

import json
import os
import subprocess

import pytest
from click.testing import CliRunner

from wrapbook_cli.core import invoices as inv
from wrapbook_cli.core import projects
from tests.test_full_e2e import _resolve_cli
from wrapbook_cli.utils import wrapbook_backend as backend

from tests import live_targets  # noqa: E402

CONTRACTOR_PID = live_targets.get()["contractor"]
EMPLOYEE_PID = live_targets.get()["employee"]

# ── synthetic fixtures ───────────────────────────────────────────────────

HEADER_HTML = """
<main><div class="main-content__inner"><header class="page-header">
 <div class="page-header__text"><h1 class="page-header__title">Test Feature</h1>
  <p class="page-header__description">Acme Films LLC</p></div>
 <div id="page-header__actions"><div id="project_worker_actions_dropdown"><ul>
  <li class="dropdown-menu__item"><button>View allowances</button></li>
  <li class="dropdown-menu__item"><a href="mailto:prod@example.com">Email project contact</a></li>
  <li class="dropdown-menu__item"><a data-turbo-frame="modal_frame" href="/u/projects/111/representation_request/new">Request to add an agent</a></li>
 </ul></div></div>
 <div class="page-header__metrics" id="project_worker_metrics">
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Start/end dates</span></p><p class="metric-block__metric">Jan 2 - 6, 2026</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Role</span></p><p class="metric-block__metric">1st AC</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Rate</span></p><p class="metric-block__metric">Invoice based payment</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Payday</span><button><span>Show tooltip</span></button></p><p class="metric-block__metric">Contact your production</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Department</span></p><p class="metric-block__metric">Camera</p></div>
 </div></header></div></main>"""

EMPLOYEE_HEADER_HTML = HEADER_HTML.replace("Invoice based payment", "$900 / 10-hour day").replace(
    '<li class="dropdown-menu__item"><a data-turbo-frame="modal_frame" href="/u/projects/111/representation_request/new">Request to add an agent</a></li>',
    "") + '<script>{"allowedText":["This worker has an agent for this deal"]}</script><p>This worker has an agent for this deal</p>'

INVOICE_HTML = """
<main><div class="flash">W-9 form required for kit rentals</div>
<header class="page-header"><h1 class="page-header__title">My Timecard</h1>
 <p class="page-header__description">Enter expenses for the week of work.</p></header>
<div class="dropdown"><button data-tracking-id="timecard.worker-week-selector" type="button">
 <span class="dropdown__button-text">Jan 10, 2026 <span class="badge badge--success">Paid</span></span></button>
 <ul><li><a href="/u/projects/111/submissions/502">Jan 17, 2026 <span class="badge">Draft</span></a></li>
 <li><a aria-current="true" href="/u/projects/111/submissions/501">Jan 10, 2026 <span class="badge">Paid</span></a></li></ul></div>
<details class="accordion"><summary>Deal summary</summary><div class="accordion__content"><span>Contractor, 1st AC, Non-Union,
      Invoice based payment</span></div></details>
<table><tr><th>Date</th><th>Type</th><th>Units</th><th>Status</th><th>Payment</th><th>Total amount</th><th></th></tr>
<tr><td>Jan 05</td><td>Other expense</td><td>1</td><td>Paid</td><td>Completed</td><td>$12.50</td><td><a href="/u/projects/111/expenses/9001">View</a></td></tr>
<tr><td>Jan 05</td><td>Kit/box fee</td><td>2</td><td>Paid</td><td>Completed</td><td>$1,000.00</td><td><a href="/u/projects/111/kit-rentals/9002">View</a></td></tr>
</table></main>"""

ITEM_HTML = """
<turbo-frame id="modal_frame"><dialog class="modal"><h2 id="modal-title">View Other expense</h2>
<span id="versioned_details_payable_expense_9001">
<table class="table-modal-expense"><thead><tr><th>Date of expense</th><th>Amount</th></tr></thead>
 <tbody><tr><td>Jan 05, 2026</td><td>$12.50</td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Work location</th></tr></thead><tbody><tr><td>Stage 1, Testville</td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Attached receipts</th></tr></thead><tbody><tr><td><p><a href="/rails/active_storage/blobs/redirect/x/receipt.jpg">receipt.jpg</a></p></td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Notes</th></tr></thead><tbody><tr><td>Parking</td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Status</th></tr></thead><tbody><tr><td><span class="badge">Paid</span></td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Payment</th></tr></thead><tbody><td><a href="/u/worker/worker_payments/7001/paystub">#00007001</a></td></tbody></table>
</span><div class="modal__footer"><p class="modal-expense__total">Total amount</p><p class="modal-expense__amt">$12.50</p></div>
</dialog></turbo-frame>"""

NEW_FORM_HTML = """
<turbo-frame id="modal_frame"><form action="/u/projects/111/submissions" id="form_payables_submission" method="post">
<input name="authenticity_token" type="hidden" value="tok"/><dialog><h2 id="modal-title">New timecard</h2>
<select id="payables_submission_start_date" name="start_date">
 <option selected="selected" value="2026-01-11">Jan 17, 2026</option><option value="2026-01-04">Jan 10, 2026</option></select>
<button data-action="click->wb--modal--component#close" type="submit">Cancel</button>
<button data-tracking-id="timecard.worker-new-create" type="submit">Create new timecard</button></dialog></form></turbo-frame>"""

AGENT_FORM_HTML = """
<turbo-frame id="modal_frame"><form action="/u/projects/111/representation_request" method="post">
<input name="authenticity_token" type="hidden" value="tok"/><dialog><h2 id="modal-title">Request to add agent</h2>
<div class="modal__content"><p>We'll notify the production company to invite your agent to Wrapbook.</p>
<input id="representation_request_agent_email" name="representation_request[agent_email]" required="required" type="email"/></div>
<button data-action="click->wb--modal--component#close" type="submit">Cancel</button>
<button type="submit">Notify production company</button></dialog></form></turbo-frame>"""

NAV_HTML = """<nav><a href="/u/projects">My projects</a><a href="/u/worker/payments">My payments</a>
<a href="/u/worker">Settings</a></nav>"""


# ── unit: parsers ────────────────────────────────────────────────────────


class TestParsers:
    def test_is_invoice_based(self):
        assert inv.is_invoice_based({"rate": "Invoice based payment"})
        assert inv.is_invoice_based({"rate": None, "deal": "Contractor, 1st AC, Non-Union, Invoice based payment"})
        assert not inv.is_invoice_based({"rate": "$900/10-hour day", "deal": "Employee, 1st AC, Non-Union"})
        assert not inv.is_invoice_based({})

    def test_project_header(self):
        h = inv.parse_project_header(HEADER_HTML)
        assert (h["name"], h["company"], h["role"], h["rate"]) == ("Test Feature", "Acme Films LLC", "1st AC",
                                                                   "Invoice based payment")
        assert h["dates"] == "Jan 2 - 6, 2026" and h["payday"] == "Contact your production"
        assert h["agent_request_path"] == "/u/projects/111/representation_request/new"
        assert "Request to add an agent" in h["actions"] and h["has_agent"] is False
        assert inv.is_invoice_based(h)

    def test_header_without_agent_link(self):
        h = inv.parse_project_header(EMPLOYEE_HEADER_HTML)
        assert h["agent_request_path"] is None and h["has_agent"] is True
        assert not inv.is_invoice_based(h)

    def test_invoice(self):
        d = inv.parse_invoice(INVOICE_HTML, 501)
        assert d["week_ending"] == "Jan 10, 2026" and d["status"] == "Paid"
        assert d["deal"] == "Contractor, 1st AC, Non-Union, Invoice based payment" and d["invoice_based"]
        assert d["description"] == "Enter expenses for the week of work."
        assert [(i["kind"], i["item_id"], i["total"]) for i in d["items"]] == [
            ("expenses", 9001, 12.5), ("kit-rentals", 9002, 1000.0)]
        assert d["items"][1]["units"] == "2" and d["items_total"] == 1012.5
        assert d["notices"] == ["W-9 form required for kit rentals"]

    def test_invoice_week_falls_back_to_link(self):
        html = INVOICE_HTML.replace('data-tracking-id="timecard.worker-week-selector"', "")
        assert inv.parse_invoice(html, 502)["week_ending"] == "Jan 17, 2026"

    def test_empty_invoice(self):
        d = inv.parse_invoice("<main><p>nothing</p></main>")
        assert d["items"] == [] and d["items_total"] == 0 and d["week_ending"] is None

    def test_item(self):
        d = inv.parse_item(ITEM_HTML)
        assert d["type"] == "Other expense" and d["date"] == "Jan 05, 2026" and d["amount"] == 12.5
        assert d["notes"] == "Parking" and d["attachments"] == ["receipt.jpg"]
        assert d["status"] == "Paid" and d["payment"] == "#00007001" and d["payment_id"] == 7001
        assert d["total"] == 12.5 and d["work_location"] == "Stage 1, Testville"

    def test_new_invoice_form(self):
        d = inv.parse_new_invoice_form(NEW_FORM_HTML)
        assert d["available"] and d["action"] == "/u/projects/111/submissions" and d["method"] == "POST"
        assert d["fields"] == ["start_date"]
        assert [(w["start_date"], w["week_ending"], w["selected"]) for w in d["weeks"]] == [
            ("2026-01-11", "Jan 17, 2026", True), ("2026-01-04", "Jan 10, 2026", False)]
        assert inv.parse_new_invoice_form("<p>no form</p>") == {"available": False, "action": None, "weeks": []}

    def test_agent_form(self):
        d = inv.parse_agent_form(AGENT_FORM_HTML)
        assert d["available"] and d["action"] == "/u/projects/111/representation_request"
        assert d["field"] == "representation_request[agent_email]" and d["required"]
        assert d["buttons"] == ["Cancel", "Notify production company"]
        assert inv.parse_agent_form("<p/>") == {"available": False}

    def test_pcard_links(self):
        assert inv.pcard_links(NAV_HTML) == []
        found = inv.pcard_links(NAV_HTML + '<a href="/u/worker/pcard_transactions">PCard</a>')
        assert found == [{"text": "PCard", "href": "/u/worker/pcard_transactions"}]


# ── unit: CLI wiring and write gating (stubs only, never the backend) ────


def _cli():
    from wrapbook_cli.cli import cli
    return cli


class TestCLIUnit:
    def test_groups_registered(self):
        cli = _cli()
        for g, subs in {"invoice": {"list", "show", "download", "weeks", "new"},
                        "pcard": {"status"}, "agent": {"request"}}.items():
            assert g in cli.commands and subs <= set(cli.commands[g].commands)

    @pytest.fixture
    def stubbed(self, monkeypatch, tmp_path):
        """Replace every backend touchpoint; record calls. Any real backend use fails the test."""
        calls = []
        monkeypatch.setenv("WRAPBOOK_CLI_SESSION", str(tmp_path / "session.json"))
        monkeypatch.delenv("WRAPBOOK_ALLOW_UNVERIFIED", raising=False)
        import wrapbook_cli.cli as wc
        monkeypatch.setattr(wc, "_session", None)

        class NoBackend:
            def __enter__(self):
                raise AssertionError("backend must not be used in unit tests")
        monkeypatch.setattr(backend, "Wrapbook", NoBackend)
        import wrapbook_cli.commands.invoices as cmd
        monkeypatch.setattr(cmd, "with_wrapbook", lambda fn: fn(None))
        monkeypatch.setattr(inv, "create_invoice", lambda wb, pid, sd, apply=False: calls.append(
            ("create", pid, sd, apply)) or {"applied": apply, "action": "/x", "start_date": sd, "week_ending": "W",
                                            "form_data": [["start_date", sd]]})
        monkeypatch.setattr(inv, "request_agent", lambda wb, pid, email, apply=False: calls.append(
            ("agent", pid, email, apply)) or {"applied": apply, "action": "/y", "project": "P",
                                              "form_data": [["representation_request[agent_email]", email]]})
        return calls

    def test_apply_is_gated(self, stubbed):
        r = CliRunner().invoke(_cli(), ["invoice", "new", "2026-01-04", "--project", "111", "--apply"])
        assert r.exit_code == 2 and "not been verified" in r.output
        r = CliRunner().invoke(_cli(), ["agent", "request", "a@example.com", "--project", "111", "--apply"])
        assert r.exit_code == 2 and "not been verified" in r.output
        assert stubbed == [], "nothing may run before the writes gate"

    def test_global_dry_run_overrides_apply(self, stubbed):
        r = CliRunner().invoke(_cli(), ["--json", "--dry-run", "invoice", "new", "2026-01-04", "--project", "111", "--apply"])
        assert r.exit_code == 0, r.output
        r2 = CliRunner().invoke(_cli(), ["--json", "--dry-run", "agent", "request", "a@example.com", "--project", "111", "--apply"])
        assert r2.exit_code == 0, r2.output
        assert stubbed == [("create", 111, "2026-01-04", False), ("agent", 111, "a@example.com", False)]
        assert json.loads(r.output)["applied"] is False

    def test_dry_run_default(self, stubbed):
        r = CliRunner().invoke(_cli(), ["agent", "request", "a@example.com", "--project", "111"])
        assert r.exit_code == 0 and "Dry run" in r.output and stubbed[0][3] is False

    def test_bad_email_rejected_before_browser(self):
        with pytest.raises(inv.InvoiceError):
            inv.request_agent(None, 111, "not-an-email")


# ── E2E: live Wrapbook (read + dry runs only) ────────────────────────────


@pytest.fixture(scope="module")
def wb():
    with backend.Wrapbook() as w:
        yield w


@pytest.fixture(scope="module")
def live_invoices(wb):
    data = inv.list_invoices(wb, CONTRACTOR_PID)
    assert data, f"no invoices on contractor project {CONTRACTOR_PID}"
    return data


def _no_leftover_tab(wb, fragment):
    # Other tools share this Chrome, so count only tabs this module could have opened.
    return not any(fragment in pg.url for pg in wb.context.pages)


def _contractor_snapshot(wb):
    rows = projects.project_details(wb, CONTRACTOR_PID)["submissions"]
    return [(s["id"], s["week_ending"], s["gross"], s["status"], s["payments"]) for s in rows]


class TestLiveInvoices:
    def test_contractor_project_detected(self, wb):
        h = inv.project_header(wb, CONTRACTOR_PID)
        assert h["invoice_based"] and h["rate"] == inv.INVOICE_RATE
        assert CONTRACTOR_PID in [p["id"] for p in inv.invoice_projects(wb)]

    def test_employee_project_is_not_invoice_based(self, wb):
        assert not inv.project_header(wb, EMPLOYEE_PID)["invoice_based"]
        with pytest.raises(inv.InvoiceError, match="not an invoice-based"):
            inv.list_invoices(wb, EMPLOYEE_PID)

    def test_list_default_scans_current_projects(self, wb, live_invoices):
        ids = {i["invoice_id"] for i in inv.list_invoices(wb)}
        assert {i["invoice_id"] for i in live_invoices} <= ids

    def test_invoice_detail_totals_match_dashboard(self, wb, live_invoices):
        for row in live_invoices:
            d = inv.get_invoice(wb, CONTRACTOR_PID, row["invoice_id"])
            assert d["invoice_based"] and d["week_ending"] == row["week_ending"] and d["status"]
            assert d["items"], "a contractor invoice should have line items"
            assert abs(d["items_total"] - row["gross"]) < 0.01, (d["items_total"], row["gross"])
            for it in d["items"]:
                assert it["kind"] in inv.ITEM_KINDS and isinstance(it["item_id"], int)
                assert it["amount"] is not None and it["total"] is not None
            if d["status"] == "Paid":
                assert d["payment_ids"] and all(isinstance(p, int) for p in d["payment_ids"])

    def test_find_invoice_project(self, wb, live_invoices):
        assert inv.find_invoice_project(wb, live_invoices[0]["invoice_id"]) == CONTRACTOR_PID

    def test_download(self, wb, live_invoices, tmp_path):
        paid = next(i for i in live_invoices if i["status"] == "Paid")
        res = inv.download_invoice(wb, CONTRACTOR_PID, paid["invoice_id"], str(tmp_path / "inv.pdf"))
        assert res["files"]
        for f in res["files"]:
            assert open(f["path"], "rb").read(5) == b"%PDF-" and f["bytes"] > 1000

    def test_new_invoice_form(self, wb):
        d = inv.new_invoice_form(wb, CONTRACTOR_PID)
        assert d["available"] and d["fields"] == ["start_date"] and d["weeks"]

    def test_create_invoice_dry_run_changes_nothing(self, wb):
        before = _contractor_snapshot(wb)
        week = inv.new_invoice_form(wb, CONTRACTOR_PID)["weeks"][-1]
        res = inv.create_invoice(wb, CONTRACTOR_PID, week["start_date"])
        assert res["applied"] is False and res["form_data"] == [["start_date", week["start_date"]]]
        assert res["action"] == f"/u/projects/{CONTRACTOR_PID}/submissions"
        assert _contractor_snapshot(wb) == before
        assert _no_leftover_tab(wb, f"/projects/{CONTRACTOR_PID}/submissions/new")

    def test_create_invoice_rejects_bad_week_and_employee_deal(self, wb):
        with pytest.raises(inv.InvoiceError, match="not open"):
            inv.create_invoice(wb, CONTRACTOR_PID, "1999-01-03")
        with pytest.raises(inv.InvoiceError, match="not invoice-based"):
            inv.create_invoice(wb, EMPLOYEE_PID, "2026-11-01")


class TestLivePCardAndAgent:
    def test_pcard_status_reports_none(self, wb):
        d = inv.pcard_status(wb)
        assert d["available"] is False and d["links"] == []
        assert all(code == 404 for code in d["probed"].values())

    def test_agent_form_live(self, wb):
        h = inv.project_header(wb, EMPLOYEE_PID)
        assert h["agent_request_path"] == f"/u/projects/{EMPLOYEE_PID}/representation_request/new"
        d = inv.parse_agent_form(wb.get_html(h["agent_request_path"], frame="modal_frame"))
        assert d["available"] and d["field"] == "representation_request[agent_email]" and d["required"]
        assert "Notify production company" in d["buttons"]

    @pytest.mark.parametrize("pid", [EMPLOYEE_PID, CONTRACTOR_PID])
    def test_agent_request_dry_run_changes_nothing(self, wb, pid):
        before = inv.project_header(wb, pid)
        res = inv.request_agent(wb, pid, "agent@example.com")
        assert res["applied"] is False
        assert res["form_data"] == [["representation_request[agent_email]", "agent@example.com"]]
        after = inv.project_header(wb, pid)
        assert after == before and after["agent_request_path"], "request link must still be offered"
        assert _no_leftover_tab(wb, "/representation_request")


# ── installed CLI (subprocess; no --apply) ───────────────────────────────


_TAB_RACE = ("TargetClosedError", "Execution context was destroyed")


class TestInvoiceCLISubprocess:
    CLI_BASE = _resolve_cli("wrapbook-cli")

    def _run(self, args, home, check=True):
        env = dict(os.environ, WRAPBOOK_CLI_HOME=str(home))
        env.pop("WRAPBOOK_CLI_SESSION", None)
        env.pop("WRAPBOOK_ALLOW_UNVERIFIED", None)
        r = subprocess.run(self.CLI_BASE + args, capture_output=True, text=True, env=env)
        if r.returncode and any(x in r.stderr for x in _TAB_RACE):
            # Another tool closed/navigated the shared tab our read borrowed (backend request #1 in
            # notes/invoices.md). Reads are idempotent, so retry once.
            r = subprocess.run(self.CLI_BASE + args, capture_output=True, text=True, env=env)
        if check:
            assert r.returncode == 0, f"{args} -> {r.returncode}\nstdout: {r.stdout[-800:]}\nstderr: {r.stderr[-800:]}"
        return r

    def test_help(self, tmp_path):
        out = self._run(["--help"], tmp_path).stdout
        assert "invoice" in out and "pcard" in out and "agent" in out
        assert "--apply" in self._run(["invoice", "new", "--help"], tmp_path).stdout

    def test_invoice_list_and_show_json(self, tmp_path):
        rows = json.loads(self._run(["--json", "invoice", "list"], tmp_path).stdout)
        mine = [r for r in rows if r["project_id"] == CONTRACTOR_PID]
        assert mine
        d = json.loads(self._run(["--json", "invoice", "show", str(mine[0]["invoice_id"]), "--no-items"], tmp_path).stdout)
        assert d["invoice_id"] == mine[0]["invoice_id"] and d["project_id"] == CONTRACTOR_PID and d["items"]

    def test_invoice_download(self, tmp_path):
        rows = json.loads(self._run(["--json", "invoice", "list", "--project", str(CONTRACTOR_PID)], tmp_path).stdout)
        paid = next(r for r in rows if r["status"] == "Paid")
        d = json.loads(self._run(["--json", "invoice", "download", str(paid["invoice_id"]),
                                  "-o", str(tmp_path / "x.pdf")], tmp_path).stdout)
        assert all(open(f["path"], "rb").read(5) == b"%PDF-" for f in d["files"])

    def test_invoice_new_dry_run(self, tmp_path):
        before = self._run(["--json", "invoice", "list", "--project", str(CONTRACTOR_PID)], tmp_path).stdout
        weeks = json.loads(self._run(["--json", "invoice", "weeks", "--project", str(CONTRACTOR_PID)], tmp_path).stdout)
        start = weeks["weeks"][-1]["start_date"]
        d = json.loads(self._run(["--json", "invoice", "new", start, "--project", str(CONTRACTOR_PID)], tmp_path).stdout)
        assert d["applied"] is False and d["start_date"] == start
        after = self._run(["--json", "invoice", "list", "--project", str(CONTRACTOR_PID)], tmp_path).stdout
        assert json.loads(after) == json.loads(before)

    def test_non_contractor_list_errors(self, tmp_path):
        r = self._run(["--json", "invoice", "list", "--project", str(EMPLOYEE_PID)], tmp_path, check=False)
        assert r.returncode == 1 and json.loads(r.stdout)["error"] == "InvoiceError"

    def test_pcard_status_json(self, tmp_path):
        d = json.loads(self._run(["--json", "pcard", "status"], tmp_path).stdout)
        assert d["available"] is False

    def test_agent_request_dry_run(self, tmp_path):
        d = json.loads(self._run(["--json", "agent", "request", "agent@example.com", "--project", str(EMPLOYEE_PID)],
                                 tmp_path).stdout)
        assert d["applied"] is False and d["form_data"][0][1] == "agent@example.com"
