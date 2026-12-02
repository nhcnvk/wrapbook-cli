"""Account, paid sick leave, timecard notes and project contacts.

Unit tests use synthetic markup shaped like Wrapbook's (no real PII). E2E tests
run against live Wrapbook through the dedicated Chrome with no skips: the two
form fills (sick time request, note) are dry runs only, and each is followed by
a re-read proving nothing changed. --apply is only exercised offline, with the
backend replaced by a fake, to prove the write gate.
"""

import json
import os
import re
import subprocess
import sys

import pytest
from click.testing import CliRunner

from wrapbook_cli.core import account as acct
from wrapbook_cli.core.session import Session
from tests.test_full_e2e import _resolve_cli
from wrapbook_cli.utils import wrapbook_backend as backend

# ── synthetic fixtures (fake people, fake numbers) ───────────────────────

WORKER_HTML = """
<main><div class="profile__info"><h1 class="profile__name">Pat Q Example</h1>
<div class="profile__subtext"><div class="worker-details">
 <p class="email pii">pat@example.test</p>
 <p class="phone pii">(555) 010-4321</p>
 <p class="address pii">1 Test St, Springfield, OR 97401-0000, US</p>
 <p class="ssn">SSN: <span class="pii">***-**-6789</span></p>
 <p class="dob pii">DOB: January 2, 1990</p>
</div></div></div>
<a href="/u/worker/edit">Edit personal tax information</a>
<table class="table-three-column">
<tr><th>Loan-Out Info</th><td>Loan out information to be completed.</td><td><a href="/u/worker/loan-out/edit">Add</a></td></tr>
<tr><th>Payment Method</th><td>Direct deposit: Checking acct - *************5555</td><td><a href="https://app.wrapbook.com/u/worker/ach/1/edit">Edit</a></td></tr>
<tr><th>End of Year Tax Forms</th><td>Your W-2 and 1099 forms will be delivered digitally</td><td><a href="/u/worker/edit">Edit</a></td></tr></table>
<table><tr><th>Paid Sick Leave</th><td>Track &amp; submit your Paid Sick Time benefit</td><td><a href="/u/worker/paid-time-off">View</a></td></tr></table>
</main>"""

USER_HTML = """
<main><table>
<tr><th>Name</th><td><span class="pii">Pat Example</span></td><td><a href="/user/edit">Edit</a></td></tr>
<tr><th>Role(s)</th><td></td><td></td></tr>
<tr><th>Emails</th><td><div class="table-three-column__stack-contents"><div class="flex">
 <span class="pii">pat@example.test</span><div><button class="badge">Primary</button></div></div></div></td></tr>
<tr><th>Phone</th><td>5550104321</td><td><a href="/user/edit">Edit</a></td></tr>
<tr><th>Multi-factor authentication</th><td></td><td><a href="/user/mfa_auth0s">Edit</a></td></tr>
<tr><th>Saved signature</th><td>Saved on Apr 1, 2026 9:00AM</td><td>Remove</td></tr>
</table></main>"""

SUBSCRIPTIONS_HTML = """
<main><form action="/user/subscriptions" method="post"><input type="hidden" name="_method" value="patch">
<div class="form-group form-group--switches"><header class="form-group__header"><p>Project Notifications</p></header>
 <input type="hidden" name="subscriptions_form[project_ended_reminder]" value="0">
 <input type="checkbox" checked id="sf_a" name="subscriptions_form[project_ended_reminder]" value="1">
 <label for="sf_a">Automated reminders to submit timecards</label></div>
<div class="form-group form-group--switches"><header class="form-group__header"><p>Marketing Emails</p></header>
 <input type="hidden" name="subscriptions_form[marketing]" value="0">
 <input type="checkbox" id="sf_b" name="subscriptions_form[marketing]" value="1">
 <label for="sf_b">Marketing</label></div>
<button type="submit">Save</button></form></main>"""

FILES_HTML = """
<main><div class="tabs"><div role="tablist">
 <button role="tab" aria-controls="p1">Requests</button><button role="tab" aria-controls="p2">Shared Files</button></div>
 <div role="tabpanel" id="p1"><div class="grid"><div>You have no file requests</div></div></div>
 <div role="tabpanel" id="p2"><table><tr><th>Name</th><th>Shared on</th></tr>
  <tr><td><a href="/u/files/uploads/9">paystub-fix.pdf</a></td><td>Nov 2, 2026</td></tr></table></div>
</div></main>"""

PTO_HTML = """
<main><div class="main-content__inner"><h1>Paid Sick Time Overview</h1>
<h4>Acme Films LLC</h4>
<div class="flex"><div class="metric-block"><p class="metric-block__label">Accrued YTD</p><p class="metric-block__metric">4.5 hrs</p></div>
<div class="metric-block"><p class="metric-block__label">Total Available</p><p class="metric-block__metric">2.5 hrs</p></div>
<div class="metric-block"><p class="metric-block__label">Pending</p><p class="metric-block__metric">1 hrs</p></div>
<div class="metric-block"><p class="metric-block__label">Used YTD</p><p class="metric-block__metric">1 hrs</p></div></div>
<ul><li><details class="accordion"><summary><div class="form-row"><div><p>Test Spot</p></div>
 <p>Used To-Date: 1 hrs | Pending: 1 hrs</p>
 <div><a data-tippy-content="Policy note" href="/u/projects/111/paid-time-off/new">Submit Sick Time</a></div></div></summary>
 <div class="accordion__content"><table class="wb-table--pto-requests"><thead><tr><th>Date</th><th>Rate</th><th>Hours (per day)</th><th>Status</th><th></th></tr></thead>
 <tbody><tr><td>Oct 3, 2026</td><td>$90.00/hr</td><td>1</td><td>Approved</td><td></td></tr>
 <tr><td>Oct 9, 2026</td><td>$90.00/hr</td><td>1</td><td>Pending</td><td></td></tr></tbody></table></div></details></li>
<li><details class="accordion"><summary><div class="form-row"><div><p>Old Shoot</p><span class="badge">Wrapped</span></div>
 <p>Used To-Date: 0 hrs | Pending: 0 hrs</p><div></div></div></summary>
 <div class="accordion__content"><div class="card-empty-state"><h2>No items found</h2></div><table><tbody></tbody></table></div></details></li></ul>
<h4>Other Co</h4>
<div class="flex"><div class="metric-block"><p class="metric-block__label">Accrued YTD</p><p class="metric-block__metric">0 hrs</p></div></div>
<div class="card-empty-state"><h2 class="card-empty-state__title">No active projects</h2>
 <p class="card-empty-state__message">There are no active projects for this company with a paid sick leave policy.</p></div>
<details class="accordion"><summary>Inactive Companies (1)</summary><div class="accordion__content">
 <details class="accordion"><summary><div class="form-row"><p>Gone Co</p><p>Total Accrued: 3 hrs | Used: 2 hrs</p></div></summary>
 <div class="accordion__content"><table><tbody><tr><td>Gone Project</td><td>Total Accrued: 3 hrs | Used: 2 hrs</td></tr></tbody></table></div></details>
</div></details>
</div></main>"""

PTO_FORM_HTML = """
<turbo-frame id="modal_frame"><form action="/u/projects/111/paid-time-off" method="post">
<input type="hidden" name="authenticity_token" value="tok">
<div class="modal-expense__project-name">Test Spot</div>
<select name="payable_paid_time_off_request[project_worker_location_id]"><option value="77">1 Stage Rd, LA, CA</option></select>
<input type="hidden" name="payable_paid_time_off_request[rate_id]" value="88">
<div class="flatpickr" data-flatpickr='{"dateFormat":"Y-m-d","wrap":true,"minDate":"2026-10-01","maxDate":"2026-10-31"}'>
 <input name="payable_paid_time_off_request[date]" type="text" value="2026-10-15"></div>
<input name="payable_paid_time_off_request[detail_attributes][hours]" type="number" max="24" min="0" value="0">
<turbo-frame id="available_hours"><div class="modal-pto-request__available-time-amount">2.50 hrs</div></turbo-frame>
<turbo-frame id="policy_details"><div class="metric-block"><p class="metric-block__label">Accrual maximum</p><p class="metric-block__metric">48 hrs</p></div></turbo-frame>
<textarea name="payable_paid_time_off_request[notes]" maxlength="500"></textarea>
<input type="file" name="payable_paid_time_off_request[append_files][]">
<button class="button button--secondary" type="submit">Cancel</button><button class="button" type="submit">Submit</button>
</form></turbo-frame>"""

NOTES_DRAWER_OPEN = """
<turbo-frame id="drawer_frame"><div class="drawer"><div class="drawer__main">
<turbo-frame id="notes_payables_submission_5" loading="lazy" src="/u/projects/1/submissions/5/notes">Loading notes...</turbo-frame></div>
<div class="drawer__footer"><form action="/u/projects/1/submissions/5/notes" method="post">
<input type="hidden" name="authenticity_token" value="t"><textarea name="payables_note[body]"></textarea>
<button type="submit">Submit</button></form></div></div></turbo-frame>"""

NOTES_DRAWER_PAID = """
<turbo-frame id="drawer_frame"><div class="drawer"><div class="drawer__main">
<turbo-frame id="notes_payables_submission_6" loading="lazy" src="/u/projects/1/submissions/6/notes">Loading notes...</turbo-frame></div>
<div class="drawer__footer"><div class="inline-banner"><h3 class="inline-banner__title">This timecard has been paid so notes are read-only</h3></div></div></div></turbo-frame>"""

NOTES_EMPTY = """<turbo-frame id="notes_payables_submission_5"><div class="inline-banner"><div class="inline-banner__text">No notes to display</div></div></turbo-frame>"""

NOTES_FILLED = """<turbo-frame id="notes_payables_submission_5">
<div id="payables_note_901" class="payable-note"><strong>Sam Coordinator</strong><time datetime="2026-11-20T10:00">Nov 20, 2026</time><p>Please fix Tuesday's meal.</p></div>
<div id="payables_note_902" class="payable-note"><strong>Pat Example</strong><time datetime="2026-11-20T11:00">Nov 20, 2026</time><p>Fixed, thanks.</p></div>
</turbo-frame>"""

DETAILS_HTML = """
<main><title>Test Spot | Wrapbook</title><div id="project_worker_actions_dropdown"><ul>
<li><a href="mailto:coord@example.test">Email project contact</a></li>
<li><a data-turbo-frame="modal_frame" href="/u/projects/111/representation_request/new">Request to add an agent</a></li></ul></div>
<table><tr><th>Week ending</th></tr></table></main>"""

AGENT_FORM = """<turbo-frame id="modal_frame"><form action="/u/projects/111/representation_request" method="post">
<input type="hidden" name="authenticity_token" value="t"><input name="representation_request[agent_email]" type="email"></form></turbo-frame>"""


# ── unit: masking ────────────────────────────────────────────────────────


def test_last4_and_masks():
    assert acct.last4("***-**-6789") == "6789"
    assert acct.last4("12") is None
    assert acct.mask_ssn("123-45-6789") == "***-**-6789"
    assert acct.mask_digits("Checking acct - *************5555") == "Checking acct - ****5555"
    assert acct.mask_digits("Account 123456789") == "Account ****6789"
    assert acct.mask_digits("Your W-2 and 1099 forms") == "Your W-2 and 1099 forms"


def test_worker_header_masks_pii():
    h = acct.parse_worker_header(WORKER_HTML)
    assert h["name"] == "Pat Q Example"
    assert h["ssn"] == "***-**-6789"
    assert h["phone_last4"] == "4321"
    assert h["address_on_file"] and h["address_state"] == "OR"
    assert h["dob_on_file"] is True
    dumped = json.dumps(h)
    assert "1990" not in dumped and "January" not in dumped and "Test St" not in dumped and "010-" not in dumped


def test_worker_links_and_items():
    links = acct.parse_worker_links(WORKER_HTML)
    assert links["personal_tax_info"] == "/u/worker/edit"
    assert links["payment_method"] == "/u/worker/ach/1/edit"
    assert links["paid_sick_leave"] == "/u/worker/paid-time-off"
    from wrapbook_cli.core import parse
    items = acct.masked_profile_items(parse.parse_worker_profile(WORKER_HTML)["items"])
    assert items["Payment Method"].endswith("****5555")
    assert "*****5555" not in items["Payment Method"]


def test_user_settings():
    u = acct.parse_user_settings(USER_HTML)
    assert u["name"] == "Pat Example"
    assert u["emails"] == [{"email": "pat@example.test", "primary": True}]
    assert u["phone_last4"] == "4321"
    assert u["roles"] is None
    assert u["saved_signature"] == "Saved on Apr 1, 2026 9:00AM"
    assert u["mfa_settings"] == "/user/mfa_auth0s"


# ── unit: notifications, support files ───────────────────────────────────


def test_notification_settings():
    n = acct.parse_notification_settings(SUBSCRIPTIONS_HTML)
    assert n == [
        {"group": "Project Notifications", "key": "project_ended_reminder",
         "label": "Automated reminders to submit timecards", "enabled": True},
        {"group": "Marketing Emails", "key": "marketing", "label": "Marketing", "enabled": False},
    ]


def test_support_files():
    f = acct.parse_support_files(FILES_HTML)
    assert f["requests"]["items"] == [] and f["requests"]["empty_message"] == "You have no file requests"
    assert f["shared_files"]["items"] == [{"Name": "paystub-fix.pdf", "Shared on": "Nov 2, 2026", "href": "/u/files/uploads/9"}]
    assert f["shared_files"]["empty_message"] is None


# ── unit: paid sick leave ────────────────────────────────────────────────


def test_parse_sick_leave():
    d = acct.parse_sick_leave(PTO_HTML)
    acme, other = d["companies"]
    assert acme["company"] == "Acme Films LLC"
    assert (acme["accrued_ytd"], acme["total_available"], acme["pending"], acme["used_ytd"]) == (4.5, 2.5, 1.0, 1.0)
    spot, old = acme["projects"]
    assert spot["project_id"] == 111 and spot["request_url"] == "/u/projects/111/paid-time-off/new"
    assert spot["request_note"] == "Policy note"
    assert (spot["used_to_date"], spot["pending"]) == (1.0, 1.0)
    assert [(h["date"], h["hours"], h["status"]) for h in spot["history"]] == [
        ("Oct 3, 2026", 1.0, "Approved"), ("Oct 9, 2026", 1.0, "Pending")]
    assert old["status"] == "Wrapped" and old["request_url"] is None and old["history"] == []
    assert other["projects"] == [] and "no active projects" in other["message"]
    assert d["inactive_companies"] == [{"company": "Gone Co", "total_accrued": 3.0, "used": 2.0,
                                        "projects": [{"project": "Gone Project", "total_accrued": 3.0, "used": 2.0}]}]


def test_parse_sick_leave_form():
    f = acct.parse_sick_leave_form(PTO_FORM_HTML)
    assert f["action"] == "/u/projects/111/paid-time-off"
    assert f["work_locations"] == [{"id": "77", "label": "1 Stage Rd, LA, CA"}]
    assert f["rate_id"] == "88"
    assert (f["min_date"], f["max_date"], f["max_hours"], f["available_hours"]) == ("2026-10-01", "2026-10-31", 24.0, 2.5)
    assert f["notes_max_length"] == 500
    assert f["policy"] == {"Accrual maximum": "48 hrs"}
    assert "payable_paid_time_off_request[detail_attributes][hours]" in f["fields"]
    assert "authenticity_token" not in f["fields"]


def test_check_sick_request():
    f = acct.parse_sick_leave_form(PTO_FORM_HTML)
    assert acct.check_sick_request(f, "2026-10-10", 2) == []
    probs = acct.check_sick_request(f, "2026-11-02", 3)
    assert any("after the latest" in p for p in probs) and any("available" in p for p in probs)
    assert any("before the earliest" in p for p in acct.check_sick_request(f, "2026-09-30", 1))
    assert acct.check_sick_request(f, "10/10/2026", 1) == ["Date '10/10/2026' is not YYYY-MM-DD"]
    assert "Hours must be more than 0" in acct.check_sick_request(f, "2026-10-10", 0)


def test_sick_leave_form_missing():
    with pytest.raises(acct.AccountError):
        acct.parse_sick_leave_form("<turbo-frame id='modal_frame'></turbo-frame>")


# ── unit: notes ──────────────────────────────────────────────────────────


def test_notes_drawer_open_and_paid():
    o = acct.parse_notes_drawer(NOTES_DRAWER_OPEN)
    assert o["can_add"] and o["form_action"] == "/u/projects/1/submissions/5/notes"
    assert o["form_fields"] == ["payables_note[body]"]
    assert o["list_src"] == "/u/projects/1/submissions/5/notes" and o["list_frame"] == "notes_payables_submission_5"
    p = acct.parse_notes_drawer(NOTES_DRAWER_PAID)
    assert not p["can_add"] and p["read_only_reason"] == "This timecard has been paid so notes are read-only"


def test_parse_notes():
    assert acct.parse_notes(NOTES_EMPTY) == []
    n = acct.parse_notes(NOTES_FILLED)
    assert [x["id"] for x in n] == [901, 902]
    assert n[0]["author"] == "Sam Coordinator"
    assert n[0]["time"] == "2026-11-20T10:00"
    assert n[0]["body"] == "Please fix Tuesday's meal."


def test_notes_count():
    assert acct.parse_notes_count('<a href="/u/projects/1/submissions/5/notes_drawer">View notes (3)</a>') == 3
    assert acct.parse_notes_count('<a href="/u/projects/1/submissions/5/notes_drawer"> Add note </a>') == 0
    assert acct.parse_notes_count("<main>no button</main>") is None


# ── unit: contacts ───────────────────────────────────────────────────────


def test_project_contacts():
    c = acct.parse_project_contacts(DETAILS_HTML)
    assert c["contacts"] == [{"role": "Email project contact", "email": "coord@example.test"}]
    assert c["agent_request_url"] == "/u/projects/111/representation_request/new"
    assert acct.parse_agent_request_form(AGENT_FORM) == {
        "action": "/u/projects/111/representation_request", "fields": ["representation_request[agent_email]"]}


# ── unit: CLI write gate (offline: backend and fills are fakes) ──────────


class _FakeWB:
    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False


@pytest.fixture
def offline_cli(monkeypatch, tmp_path):
    from wrapbook_cli import cli as wrapbook_cli
    sess = Session(tmp_path / "session.json")
    monkeypatch.setattr(wrapbook_cli, "_session", sess)
    monkeypatch.setattr(backend, "Wrapbook", _FakeWB)
    monkeypatch.delenv("WRAPBOOK_ALLOW_UNVERIFIED", raising=False)
    calls = []

    def fake_note(wb, pid, sid, text, apply=False):
        calls.append(("note", pid, sid, text, apply))
        return {"action": f"/u/projects/{pid}/submissions/{sid}/notes", "form_data": [["payables_note[body]", text]],
                "applied": apply}

    def fake_sick(wb, pid, date, hours, notes, loc, apply=False):
        calls.append(("sick", pid, date, hours, apply))
        return {"project_id": pid, "form_data": [], "date_value": date, "available_hours": 1.0,
                "allowed_dates": [None, None], "problems": [], "applied": apply}
    monkeypatch.setattr(acct, "add_note", fake_note)
    monkeypatch.setattr(acct, "sick_leave_request", fake_sick)
    return wrapbook_cli.cli, sess, calls


def test_cli_dry_run_by_default(offline_cli):
    cli, sess, calls = offline_cli
    r = CliRunner().invoke(cli, ["notes", "add", "hello", "--timecard", "5", "--project", "1"])
    assert r.exit_code == 0, r.output
    assert "Dry run" in r.output and calls == [("note", 1, 5, "hello", False)]


def test_cli_apply_blocked_until_writes_verified(offline_cli):
    cli, sess, calls = offline_cli
    r = CliRunner().invoke(cli, ["notes", "add", "hello", "--timecard", "5", "--project", "1", "--apply"])
    assert r.exit_code != 0 and "not been verified" in r.output
    r = CliRunner().invoke(cli, ["sick-leave", "request", "--date", "2026-10-10", "--hours", "1", "--project", "1", "--apply"])
    assert r.exit_code != 0 and "not been verified" in r.output
    assert calls == []


def test_cli_global_dry_run_overrides_apply(offline_cli):
    cli, sess, calls = offline_cli
    # --dry-run turns --apply off before the write gate is even consulted.
    r = CliRunner().invoke(cli, ["--dry-run", "sick-leave", "request", "--date", "2026-10-10", "--hours", "1",
                                 "--project", "1", "--apply"])
    assert r.exit_code == 0, r.output
    assert calls == [("sick", 1, "2026-10-10", 1.0, False)]
    r = CliRunner().invoke(cli, ["--dry-run", "notes", "add", "x", "--timecard", "5", "--project", "1", "--apply"])
    assert r.exit_code == 0 and calls[-1] == ("note", 1, 5, "x", False)


def test_project_contacts_registered_on_project_group():
    from wrapbook_cli.cli import cli
    assert "contacts" in cli.commands["project"].commands
    for grp, cmds in {"account": {"show", "notifications", "support-files"}, "sick-leave": {"show", "request"},
                      "notes": {"list", "add"}}.items():
        assert cmds <= set(cli.commands[grp].commands)


# ── E2E: live Wrapbook (no skips) ────────────────────────────────────────

from tests import live_targets  # noqa: E402

T = live_targets.get()
DRAFT = tuple(T["draft"])
PAID = [tuple(x) for x in T["paid"]]
DIGITS9 = re.compile(r"\d{3}-?\d{2}-?\d{4}|\d{9,}")


@pytest.fixture(scope="module")
def wb():
    with backend.Wrapbook() as w:
        yield w


@pytest.fixture(scope="module")
def pto(wb):
    return acct.sick_leave(wb)


def _requestable(pto):
    for c in pto["companies"]:
        for p in c["projects"]:
            if p["request_url"]:
                return c["company"], p
    raise AssertionError("No project with a 'Submit Sick Time' link on the Paid Sick Time page")


class TestLiveAccount:
    def test_profile_is_masked(self, wb):
        d = acct.account_profile(wb)
        w = d["worker"]
        assert w["name"] and "@" in (w["email"] or "")
        assert re.fullmatch(r"\*\*\*-\*\*-\d{4}", w["ssn"] or "")
        assert w["phone_last4"] is None or re.fullmatch(r"\d{4}", w["phone_last4"])
        assert "dob" not in w and "date_of_birth" not in json.dumps(d)
        dumped = json.dumps(d)
        assert not DIGITS9.search(dumped), "unmasked 9+ digit number in account output"
        assert not re.search(r"\d{5,}", d["items"].get("Payment Method", "")), "bank number not masked"
        assert d["links"]["paid_sick_leave"] == "/u/worker/paid-time-off"
        assert d["user"]["emails"] and any(e["primary"] for e in d["user"]["emails"])

    def test_notifications(self, wb):
        n = acct.notification_settings(wb)
        keys = {x["key"] for x in n}
        assert {"project_ended_reminder", "marketing"} <= keys
        assert all(isinstance(x["enabled"], bool) and x["label"] for x in n)

    def test_support_files(self, wb):
        f = acct.support_files(wb)
        assert set(f) >= {"requests", "shared_files"}
        for tab in f.values():
            assert tab["items"] or tab["empty_message"]


class TestLiveSickLeave:
    def test_balances(self, pto):
        assert pto["companies"]
        for c in pto["companies"]:
            assert c["company"]
            for k in ("accrued_ytd", "total_available", "pending", "used_ytd"):
                assert c[k] is None or c[k] >= 0
        _requestable(pto)

    def test_request_form_fields(self, wb, pto):
        _, p = _requestable(pto)
        f = acct.sick_leave_form(wb, p["project_id"])
        for name in ("payable_paid_time_off_request[date]", "payable_paid_time_off_request[detail_attributes][hours]",
                     "payable_paid_time_off_request[project_worker_location_id]", "payable_paid_time_off_request[notes]"):
            assert name in f["fields"]
        assert f["work_locations"] and f["available_hours"] is not None

    def test_request_dry_run_changes_nothing(self, wb, pto):
        company, p = _requestable(pto)
        f = acct.sick_leave_form(wb, p["project_id"])
        day = f["min_date"] or f["date_default"]
        hours = min(f["available_hours"] or 0.1, 0.1) or 0.1
        res = acct.sick_leave_request(wb, p["project_id"], day, hours, "dry run", apply=False)
        assert res["applied"] is False
        fd = dict(res["form_data"])
        assert fd["payable_paid_time_off_request[date]"] == day
        assert float(fd["payable_paid_time_off_request[detail_attributes][hours]"]) == hours
        assert "authenticity_token" not in fd
        after = acct.sick_leave(wb, company)
        c_before = next(c for c in pto["companies"] if c["company"] == company)
        c_after = next(c for c in after["companies"] if c["company"] == company)
        assert c_after == c_before, "sick leave balances/history changed after a dry run"


class TestLiveNotes:
    def test_draft_notes(self, wb):
        d = acct.timecard_notes(wb, *DRAFT)
        assert d["can_add"] and d["form_fields"] == ["payables_note[body]"]
        assert d["count"] == len(d["notes"])

    @pytest.mark.parametrize("pid,sid", PAID)
    def test_paid_notes_read_only(self, wb, pid, sid):
        d = acct.timecard_notes(wb, pid, sid)
        assert not d["can_add"] and "read-only" in (d["read_only_reason"] or "")
        assert d["count"] == len(d["notes"])

    def test_add_note_dry_run_changes_nothing(self, wb):
        before = acct.timecard_notes(wb, *DRAFT)
        res = acct.add_note(wb, *DRAFT, "wrapbook-cli dry run, never posted", apply=False)
        assert res["applied"] is False
        assert dict(res["form_data"])["payables_note[body]"] == "wrapbook-cli dry run, never posted"
        after = acct.timecard_notes(wb, *DRAFT)
        assert after["count"] == before["count"] and after["notes"] == before["notes"]

    def test_add_note_refused_on_paid(self, wb):
        with pytest.raises(acct.AccountError, match="read-only"):
            acct.add_note(wb, *PAID[0], "x", apply=False)


class TestLiveContacts:
    @pytest.mark.parametrize("pid", sorted({p for p, _ in PAID} | {DRAFT[0]}))
    def test_contacts(self, wb, pid):
        d = acct.project_contacts(wb, pid)
        assert d["contacts"] and all("@" in c["email"] for c in d["contacts"])
        assert d["agent_request_url"] == f"/u/projects/{pid}/representation_request/new"
        assert d["agent_request_form"]["fields"] == ["representation_request[agent_email]"]


# ── E2E: installed CLI as a subprocess ───────────────────────────────────


class TestCLISubprocess:
    CLI_BASE = _resolve_cli("wrapbook-cli")

    def _run(self, args, tmp_path, check=True):
        env = dict(os.environ, WRAPBOOK_CLI_HOME=str(tmp_path),
                   WRAPBOOK_CLI_SESSION=str(tmp_path / "session.json"))
        env.pop("WRAPBOOK_ALLOW_UNVERIFIED", None)
        r = subprocess.run(self.CLI_BASE + args, capture_output=True, text=True, env=env, timeout=180)
        if check:
            assert r.returncode == 0, r.stderr + r.stdout
        return r

    def test_notifications_json(self, tmp_path):
        d = json.loads(self._run(["--json", "account", "notifications"], tmp_path).stdout)
        assert any(x["key"] == "project_ended_reminder" for x in d)

    def test_account_show_masked(self, tmp_path):
        out = self._run(["--json", "account", "show"], tmp_path).stdout
        d = json.loads(out)
        assert re.fullmatch(r"\*\*\*-\*\*-\d{4}", d["worker"]["ssn"])
        assert not DIGITS9.search(out)

    def test_notes_add_dry_run_then_list(self, tmp_path):
        pid, sid = DRAFT
        before = json.loads(self._run(["--json", "notes", "list", str(sid), "--project", str(pid)], tmp_path).stdout)
        r = json.loads(self._run(["--json", "notes", "add", "subprocess dry run", "--timecard", str(sid),
                                  "--project", str(pid)], tmp_path).stdout)
        assert r["applied"] is False
        after = json.loads(self._run(["--json", "notes", "list", str(sid), "--project", str(pid)], tmp_path).stdout)
        assert after["count"] == before["count"] and after["notes"] == before["notes"]

    def test_project_contacts_json(self, tmp_path):
        d = json.loads(self._run(["--json", "project", "contacts", str(DRAFT[0])], tmp_path).stdout)
        assert d["contacts"] and d["agent_request_url"].endswith("/representation_request/new")
