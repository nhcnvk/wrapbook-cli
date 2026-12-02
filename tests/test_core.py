"""Unit tests: synthetic fixtures shaped like Wrapbook/Crew Call markup. No browser, no network."""

import json
import os
import stat

import pytest
from click.testing import CliRunner

from wrapbook_cli.core import allowances as kit
from wrapbook_cli.core import importers, parse
from wrapbook_cli.core import timecard as tc
from wrapbook_cli.core.session import Session, _locked_save_json

# ── fixtures ─────────────────────────────────────────────────────────────

PROJECTS_HTML = """
<main>
<div class="card-next"><div class="card-next__header"><div class="flex flex--column gap-12">
  <div class="flex gap-8"><span>Declined timecard</span></div>
  <h2 class="text-header-20">Acme Films LLC</h2><h3 class="text-header-24">Test Spot</h3></div></div>
 <div class="card-next__body"><h4 class="text-body-14-semibold">1st AC</h4>
  <div><p class="text-body-12-semibold">Start/end dates</p><p class="text-body-12">Nov 1 - 20, 2026</p></div>
  <div><p class="text-body-12-semibold">Job &amp; pay</p><p class="text-body-12">Employee, 1st AC, Non-Union</p>
   <p class="text-body-12">Rate: $900/10-hour day</p><p class="text-body-12">Kit/box rentals: $200.00/day</p></div></div>
 <div class="card-next__footer"><a href="/u/projects/111/details">View project</a></div></div>
<div class="card-next"><div class="card-next__header"><div class="flex gap-8"></div>
  <h2>Other Co</h2><h3>Second</h3></div>
 <div class="card-next__body"><h4>2nd AC</h4>
  <div><p class="text-body-12-semibold">Start/end dates</p><p class="text-body-12">Oct 2, 2026</p></div>
  <div><p class="text-body-12-semibold">Job &amp; pay</p><p class="text-body-12">Employee, 2nd AC, Non-Union</p>
   <p class="text-body-12">Rate: $1,025/week</p></div></div>
 <div class="card-next__footer"><a href="/u/projects/222/details">View project</a></div></div>
<h2>Past Projects</h2>
<table><tr><th>Project</th><th>Company</th><th>Job Title</th><th></th></tr>
<tr><td>Old Job</td><td>Old Co</td><td>Data Wrangler</td><td><a href="/u/projects/99/details">View</a></td></tr></table>
</main>"""

DETAILS_HTML = """
<table><tr><th>Week ending</th><th>Days Hours</th><th>Allowances</th><th>Gross</th><th></th><th>Timecard status</th><th>Payments</th><th>Created on</th><th></th></tr>
<tr><td><a href="/u/projects/111/submissions/501/edit">Nov 21, 2026</a></td><td>-</td><td>-</td><td>$0.00</td><td></td><td>Draft</td><td>-</td><td>Dec 01, 2026 10:07pm
   by Test</td><td><a href="/u/projects/111/submissions/501/edit">View</a></td></tr>
<tr><td><a href="/u/projects/111/submissions/500">Nov 14, 2026</a></td><td>2&nbsp;days 23.5&nbsp;hrs</td><td>1</td><td>$2,345.67</td><td></td><td>Paid</td><td>2</td><td>Nov 17, 2026</td><td><a href="/u/projects/111/submissions/500">View</a></td></tr>
</table>"""

TIMECARD_HTML = """
<main><a href="/u/projects/111/submissions/500">Nov 14, 2026 Paid</a>
<p>W-9 form required for kit rentals</p>
<p>Deal summary</p><p>Employee, 1st AC,
   $900/10-hour day</p>
<div class="timecard-summary" id="versioned_breakdown_payable_shift_777">
 <h3 class="timecard-summary__title">Wed, Nov 11</h3>
 <p class="timecard-summary__gross-wages"><span class="timecard-summary__gross-wages-amt">$900.00</span></p>
 <table class="table-timecard-details">
  <tr><th>Start</th><td>10:30</td></tr>
  <tr><th>Meal 1</th><td>13:30 – 14:00</td></tr>
  <tr><th>Meal 2</th><td><span>-</span> – <span>-</span></td></tr>
  <tr><th>End</th><td>18:00</td></tr></table>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Time Worked</p><p class="timecard-summary__item-data">7 hrs</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Standard Wages</p><p class="timecard-summary__item-data">$600.00 • 8 hrs @ $75.0000/h</p></div>
</div>
<p>Gross wages</p><p>$2,237.00</p><p>Status</p><p>Paid</p><p>Payment</p><p>2</p>
<table><tr><th>Date</th><th>Type</th><th>Units</th><th>Status</th><th>Payment</th><th>Total amount</th><th></th></tr>
<tr><td>Nov 12</td><td>Kit/box fee</td><td>1</td><td>Paid</td><td>Completed</td><td>$777.00</td><td><a href="/u/projects/111/kit-rentals/888">View</a></td></tr></table>
</main>"""

FORM_HTML = """
<form id="form_payables_submission_501" action="/u/projects/111/submissions/501" method="post">
<input type="hidden" name="_method" value="patch"><input type="hidden" name="authenticity_token" value="x">
""" + "".join(f"""
<input type="hidden" name="payables_submission[shifts_attributes][{i}][date]" value="2026-11-{15 + i}">
<input type="hidden" name="payables_submission[shifts_attributes][{i}][_dirty]" value="0">
<select name="payables_submission[shifts_attributes][{i}][project_worker_location_id]"><option value="55">San Francisco, CA, US</option></select>
<input type="hidden" name="payables_submission[shifts_attributes][{i}][rate_id]" value="66">
<input type="text" name="payables_submission[shifts_attributes][{i}][detail_attributes][localized_start_at]" value="">
""" for i in range(7)) + """
<select name="payables_submission[value]"><option value="">Search</option>
<option value="/u/projects/111/kit-rentals/new?date=2026-11-20&amp;payables_submission_id=501&amp;start_date=2026-11-15">Kit/box fee</option>
<option value="/u/projects/111/meal-per-diems/new?date=2026-11-20&amp;start_date=2026-11-15&amp;taxable=false">Per diem</option>
</select><button type="submit">Save</button></form>"""

PAYMENTS_HTML = """
<table><tr><th>Status</th><th>Production Entity</th><th>Project</th><th>Items</th><th>Issued at</th><th>Net pay</th><th></th></tr>
<tr><td>Completed</td><td>Acme</td><td>Test Spot</td><td>2</td><td>Nov 23, 2026</td><td>$1,111.11</td>
<td><a href="/u/worker/worker_payments/42/paystub">View Paystub</a><a href="/u/worker/worker_payments/42/paystub.pdf">PDF</a></td></tr></table>
<a rel="next" href="/u/worker/payments?page=2">Next</a>"""

KIT_HTML = """<div>View Kit/box fee<p>Date of expense</p><p>Daily amount</p><p>Oct 19, 2026</p><p>$1,250.00</p>
<p>Work location</p><p>San Francisco, CA, US</p><p>List kit items</p><p>• Monitor: $250/day</p><p>• Batteries: $150/day</p>
<p>Status</p><p>Paid</p><p>Payment</p><p>#00000042</p><p>Total amount</p><p>$1,250.00</p></div>"""

NEW_TC_HTML = """<form action="/u/projects/111/submissions" method="post"><select name="start_date">
<option value="2026-11-15">Nov 21, 2026</option><option value="2026-11-08">Nov 14, 2026</option></select></form>"""

CREWCALL_CSV = """JOB NAME,PROD. COMPANY,
Spot,Acme,

LABOR,EQUIPMENT,MILEAGE,TOTAL
2000.0,400.0,10.0,2410.0

SHOOT DAY 01,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/16/26,,0.5,8:00 AM,1:00 PM,1:30 PM,0.5,7:30 PM,7:30 PM,0.0,7:30 PM,0.0

CHARGEABLE MILEAGE,,RATE PER MILE:,0.76
START LOCATION,END LOCATION,MILES,INCOME
A,B,6.5,4.94
TOTAL:,,13.1,9.96

SHOOT DAY 02,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/17/26,,0.0,7:00 AM,12:00 PM,1:00 PM,1.0,6:00 PM,6:30 PM,0.5,9:00 PM,0.0
"""

# ── timecard.py ──────────────────────────────────────────────────────────


@pytest.mark.parametrize("raw,minutes", [
    ("07:00", 420), ("7:00", 420), ("19:30", 1170), ("7am", 420), ("7:30 pm", 1170), ("7:30PM", 1170),
    ("0730", 450), ("7.5", 450), ("19.25", 1155), ("12pm", 720), ("12am", 0), ("12:15 a.m.", 15), ("23:59", 1439), ("8", 480),
])
def test_parse_time_formats(raw, minutes):
    assert tc.parse_time(raw) == minutes


@pytest.mark.parametrize("bad", ["25:00", "7:75", "13pm", "noon", "", "7:3"])
def test_parse_time_rejects(bad):
    with pytest.raises(tc.TimeError):
        tc.parse_time(bad)


@pytest.mark.parametrize("minutes,out", [(0, "12:00AM"), (420, "7:00AM"), (720, "12:00PM"), (1170, "7:30PM"),
                                         (1439, "11:59PM"), (1440 + 60, "1:00AM")])
def test_to_wrapbook(minutes, out):
    assert tc.to_wrapbook(minutes) == out


def test_parse_range():
    assert tc.parse_range("13:00-13:30") == (780, 810)
    assert tc.parse_range("1pm to 1:30pm") == (780, 810)
    with pytest.raises(tc.TimeError):
        tc.parse_range("13:00")


def test_build_day_fields_and_hours():
    d = tc.build_day("2026-11-20", "7am", "7:30pm", ["1pm-1:30pm"])
    assert d["fields"]["localized_start_at"] == "7:00AM"
    assert d["fields"]["localized_end_at"] == "7:30PM"
    assert d["fields"]["localized_meal_1_start_at"] == "1:00PM"
    assert d["fields"]["localized_meal_2_start_at"] == ""
    assert d["summary"]["hours_on_clock"] == 12.0
    assert d["warnings"] == []


def test_build_day_two_meals():
    d = tc.build_day("2026-11-20", "06:00", "22:00", ["12:00-12:30", "18:00-18:30"])
    assert d["fields"]["localized_meal_2_end_at"] == "6:30PM"
    assert d["summary"]["hours_on_clock"] == 15.0


def test_build_day_overnight_warns():
    d = tc.build_day("2026-11-20", "18:00", "02:00", ["22:00-22:30"])
    assert d["summary"]["hours_on_clock"] == 7.5
    assert any("midnight" in w for w in d["warnings"])


@pytest.mark.parametrize("kwargs", [
    dict(date="2026-13-01", start="7", end="19"),
    dict(date="2026-11-20", start="7", end=None),
    dict(date="2026-11-20", start="07:00", end="07:00"),
    dict(date="2026-11-20", start="08:00", end="18:00", meals=["07:00-07:30"]),
    dict(date="2026-11-20", start="08:00", end="18:00", meals=["12:00-13:00", "12:30-13:30"]),
    dict(date="2026-11-20", start="08:00", end="18:00", meals=["10:00-10:30", "12:00-12:30", "14:00-14:30"]),
])
def test_build_day_rejects(kwargs):
    with pytest.raises(tc.TimeError):
        tc.build_day(**kwargs)


def test_clear_and_copy_day():
    c = tc.build_day("2026-11-20", clear=True)
    assert set(c["fields"].values()) == {""}
    d = tc.copy_day(tc.build_day("2026-11-19", "8", "18"), "2026-11-20")
    assert d["date"] == "2026-11-20" and d["fields"]["localized_end_at"] == "6:00PM"


# ── allowances.py ────────────────────────────────────────────────────────


def test_build_kit_totals(tmp_path):
    f = tmp_path / "items.txt"
    f.write_text("Monitor\nBatteries\n")
    k = kit.build_kit("2026-11-20", 250, 2, items_file=str(f))
    assert k["total"] == 500 and k["unit_amount"] == 250 and k["notes"] == "Monitor\nBatteries"


@pytest.mark.parametrize("kwargs", [
    dict(date="2026-11-20", daily=0, items="x"), dict(date="2026-11-20", daily=-5, items="x"),
    dict(date="2026-11-20", daily=100, units=0, items="x"), dict(date="nope", daily=100, items="x"),
    dict(date="2026-11-20", daily=100), dict(date="2026-11-20", daily=100, files=["/nonexistent/inv.csv"]),
])
def test_build_kit_rejects(kwargs):
    with pytest.raises(kit.KitError):
        kit.build_kit(**kwargs)


def test_build_kit_file_only(tmp_path):
    f = tmp_path / "inv.csv"
    f.write_text("item,rate\n")
    k = kit.build_kit("2026-11-20", 100, files=[str(f)])
    assert k["files"] == [str(f)] and k["notes"] == ""


def test_kit_list_from_lines():
    txt = kit.kit_list_from_lines([("Monitor", 250, 1), ("Receiver", 100, 2)], days=2)
    assert "• Receiver: $100/day × 2 = $200" in txt
    assert "Gear subtotal: $450/day" in txt and "2 days: $900" in txt


# ── parse.py ─────────────────────────────────────────────────────────────


@pytest.mark.parametrize("s,v", [("$1,250.00", 1250.0), ("$0.00", 0.0), ("-", None), ("", None),
                                 ("($5.00)", -5.0), ("-$3.50", -3.5), ("$600.00 • 8 hrs", 600.00)])
def test_money(s, v):
    assert parse.money(s) == v


def test_parse_projects():
    d = parse.parse_projects(PROJECTS_HTML)
    a, b = d["current"]
    assert a["id"] == 111 and a["company"] == "Acme Films LLC" and a["name"] == "Test Spot"
    assert a["rate"] == "$900/10-hour day" and a["kit_rate"] == "$200.00/day"
    assert a["deal"] == "Employee, 1st AC, Non-Union" and a["flags"] == ["Declined timecard"]
    assert b["id"] == 222 and b["kit_rate"] is None and b["flags"] == []
    assert d["past"] == [{"id": 99, "name": "Old Job", "company": "Old Co", "job_title": "Data Wrangler"}]


def test_parse_project_details():
    subs = parse.parse_project_details(DETAILS_HTML)["submissions"]
    draft, paid = subs
    assert draft["id"] == 501 and draft["editable"] and draft["status"] == "Draft" and draft["gross"] == 0.0
    assert draft["created"] == "Dec 01, 2026 10:07pm by Test"
    assert paid["id"] == 500 and not paid["editable"] and paid["days"] == 2 and paid["hours"] == 23.5
    assert paid["gross"] == 2345.67 and paid["allowances"] == "1"


def test_parse_timecard():
    t = parse.parse_timecard(TIMECARD_HTML)
    assert t["week_ending"] == "Nov 14, 2026" and t["status"] == "Paid" and t["gross"] == 2237.0
    assert t["deal"] == "Employee, 1st AC, $900/10-hour day"
    day = t["days"][0]
    assert day["shift_id"] == 777 and day["gross"] == 900.0
    assert day["times"]["Meal 1"] == ["13:30", "14:00"] and day["times"]["Meal 2"] is None
    assert day["times"]["Start"] == "10:30" and day["items"]["Time Worked"] == "7 hrs"
    assert t["allowances"][0]["total"] == 777.0 and t["allowances"][0]["href"].endswith("/kit-rentals/888")
    assert t["notices"] == ["W-9 form required for kit rentals"]


def test_parse_timecard_form():
    f = parse.parse_timecard_form(FORM_HTML)
    assert f["editable"] and f["week_start"] == "2026-11-15" and f["action"] == "/u/projects/111/submissions/501"
    assert [s["date"] for s in f["shifts"]] == [f"2026-11-{d}" for d in range(15, 22)]
    assert f["shifts"][0]["project_worker_location_id"] == "55" and "localized_start_at" in f["shifts"][0]
    kinds = {t["kind"]: t for t in f["allowance_types"]}
    assert set(kinds) == {"kit-rentals", "meal-per-diems"} and kinds["meal-per-diems"]["taxable"] == "false"


def test_parse_timecard_form_not_draft():
    assert parse.parse_timecard_form("<main>read only</main>") == {"editable": False, "shifts": [], "allowance_types": []}


def test_parse_new_timecard_options():
    assert parse.parse_new_timecard_options(NEW_TC_HTML) == [
        {"start_date": "2026-11-15", "week_ending": "Nov 21, 2026"},
        {"start_date": "2026-11-08", "week_ending": "Nov 14, 2026"}]


def test_parse_kit_rental():
    k = parse.parse_kit_rental(KIT_HTML)
    assert k["date"] == "Oct 19, 2026" and k["daily_amount"] == 1250.0 and k["total"] == 1250.0
    assert k["items"] == "• Monitor: $250/day\n• Batteries: $150/day" and k["payment"] == "#00000042"


def test_parse_payments_and_next():
    p = parse.parse_payments(PAYMENTS_HTML)
    assert p == [{"id": 42, "status": "Completed", "entity": "Acme", "project": "Test Spot", "items": "2",
                  "issued": "Nov 23, 2026", "net_pay": 1111.11, "paystub": "/u/worker/worker_payments/42/paystub",
                  "paystub_pdf": "/u/worker/worker_payments/42/paystub.pdf"}]
    assert parse.next_page_link(PAYMENTS_HTML) == "/u/worker/payments?page=2"
    assert parse.next_page_link("<a href='#'>x</a>") is None


# ── importers.py ─────────────────────────────────────────────────────────


def test_parse_crewcall_report():
    r = importers.parse_crewcall_report(CREWCALL_CSV)
    assert r["job"] == {"name": "Spot", "company": "Acme"}
    assert r["totals"]["equipment"] == 400.0
    d1, d2 = r["days"]
    assert d1["date"] == "2026-11-16" and d1["meals"] == ["1:00 PM-1:30 PM"] and d1["mileage_miles"] == 13.1
    assert d1["am_travel_h"] == 0.5
    assert d2["meals"] == ["12:00 PM-1:00 PM", "6:00 PM-6:30 PM"] and d2["end"] == "9:00 PM"


def test_crewcall_to_days():
    days, notes = importers.crewcall_to_days(importers.parse_crewcall_report(CREWCALL_CSV))
    assert days[0]["fields"]["localized_start_at"] == "8:00AM" and days[0]["source"] == "Shoot Day 01"
    assert days[1]["fields"]["localized_meal_2_end_at"] == "6:30PM"
    assert days[1]["summary"]["hours_on_clock"] == 12.5
    joined = "\n".join(notes)
    assert "13.1 chargeable miles" in joined and "$400.00 equipment" in joined and "travel" in joined


def test_crewcall_bad_date():
    with pytest.raises(ValueError):
        importers.parse_crewcall_report(CREWCALL_CSV.replace("11/16/26", "16th Nov"))


# ── session.py ───────────────────────────────────────────────────────────


def test_session_roundtrip_and_mode(tmp_path):
    p = tmp_path / "s.json"
    s = Session(p)
    s.use_project(111, "Test Spot")
    s.use_timecard(501, "Nov 21, 2026", "2026-11-15")
    s.stage(tc.build_day("2026-11-20", "7", "19"))
    s.save_session()
    assert stat.S_IMODE(os.stat(p).st_mode) == 0o600
    s2 = Session(p)
    assert s2.data["submission_id"] == 501 and [d["date"] for d in s2.staged] == ["2026-11-20"]


def test_session_switch_clears_staged(tmp_path):
    s = Session(tmp_path / "s.json")
    s.use_project(111)
    s.use_timecard(501)
    s.stage(tc.build_day("2026-11-20", "7", "19"))
    s.use_timecard(502)
    assert s.staged == []
    s.use_timecard(502)
    s.stage(tc.build_day("2026-11-20", "7", "19"))
    s.use_project(222)
    assert s.staged == [] and s.data["submission_id"] is None


def test_session_unstage_and_order(tmp_path):
    s = Session(tmp_path / "s.json")
    for d in ("2026-11-21", "2026-11-19", "2026-11-20"):
        s.stage(tc.build_day(d, "7", "19"))
    assert [d["date"] for d in s.staged] == ["2026-11-19", "2026-11-20", "2026-11-21"]
    s.unstage("2026-11-20")
    assert len(s.staged) == 2
    s.unstage()
    assert s.staged == []


def test_locked_save_json_truncates(tmp_path):
    p = tmp_path / "x.json"
    _locked_save_json(p, {"a": "x" * 100})
    _locked_save_json(p, {"a": 1})
    assert json.loads(p.read_text()) == {"a": 1}


# ── CLI (no browser needed) ──────────────────────────────────────────────


@pytest.fixture
def runner(tmp_path, monkeypatch):
    monkeypatch.setenv("WRAPBOOK_CLI_SESSION", str(tmp_path / "session.json"))
    monkeypatch.delenv("WRAPBOOK_ALLOW_UNVERIFIED", raising=False)
    import wrapbook_cli.cli as m

    monkeypatch.setattr(m, "_session", None)
    return CliRunner(), m, tmp_path


def test_cli_stage_flow(runner):
    r, m, tmp = runner
    assert r.invoke(m.cli, ["timecard", "set-day", "2026-11-20", "--start", "7am", "--end", "7pm",
                            "--meal", "1pm-1:30pm"], obj={}).exit_code == 0
    m._session = None
    assert r.invoke(m.cli, ["timecard", "copy-day", "2026-11-20", "2026-11-21"], obj={}).exit_code == 0
    m._session = None
    out = r.invoke(m.cli, ["--json", "timecard", "staged"], obj={})
    data = json.loads(out.output)
    assert [d["date"] for d in data["staged"]] == ["2026-11-20", "2026-11-21"]


def test_cli_bad_time_is_clean_error(runner):
    r, m, _ = runner
    out = r.invoke(m.cli, ["--json", "timecard", "set-day", "2026-11-20", "--start", "7am", "--end", "noonish"], obj={})
    assert out.exit_code == 1 and json.loads(out.output)["error"] == "TimeError"


def test_cli_global_dry_run_does_not_persist(runner):
    r, m, tmp = runner
    r.invoke(m.cli, ["--dry-run", "timecard", "set-day", "2026-11-20", "--start", "7", "--end", "19"], obj={})
    assert not (tmp / "session.json").exists()


def test_cli_write_gate(runner):
    r, m, _ = runner
    r.invoke(m.cli, ["timecard", "set-day", "2026-11-20", "--start", "7", "--end", "19"], obj={})
    m._session = None
    out = r.invoke(m.cli, ["timecard", "save", "--apply", "--project", "1", "501"], obj={})
    assert out.exit_code == 2 and "not been verified" in out.output
    out = r.invoke(m.cli, ["kit", "add", "--date", "2026-11-20", "--daily", "100", "--items", "x", "--apply",
                           "--project", "1", "--timecard", "501"], obj={})
    assert out.exit_code == 2


def test_cli_config_set(runner):
    r, m, tmp = runner
    assert r.invoke(m.cli, ["config", "set", "writes_verified", "true"], obj={}).exit_code == 0
    assert json.loads((tmp / "session.json").read_text())["config"]["writes_verified"] is True


def test_cli_import_crewcall(runner):
    r, m, tmp = runner
    f = tmp / "report.csv"
    f.write_text(CREWCALL_CSV)
    out = r.invoke(m.cli, ["--json", "import", "crewcall", str(f), "--stage"], obj={})
    assert out.exit_code == 0, out.output
    data = json.loads(out.output)
    assert [d["date"] for d in data["days"]] == ["2026-11-16", "2026-11-17"] and data["staged"]
    assert len(json.loads((tmp / "session.json").read_text())["staged"]) == 2


def test_cli_requires_project(runner):
    r, m, _ = runner
    out = r.invoke(m.cli, ["timecard", "show"], obj={})
    assert out.exit_code == 2 and "project use" in out.output


# ── tax documents / onboarding parsers ───────────────────────────────────

WITHHOLDING_HTML = """<table>
<tr><td>W-4</td><td><a href="/encrypted-attachments/abc/W-4.pdf?disposition=attachment">Download</a>
 <a href="/u/worker/forms/W4101/edit">Edit</a><a href="/u/worker/forms/W4101">View</a></td></tr>
<tr><td>W-9 Form</td><td><a href="/u/worker/W-9-form/download.pdf">Download</a><a href="/u/worker/W-9-form/edit">Edit</a></td></tr>
<tr><td>Federal</td><td><a href="/u/worker/flows/FEDERAL/edit">Edit</a></td></tr></table>"""

YEAR_END_HTML = """<table>
<tr><td>2025 Form W-2
      (Worker Copy)</td><td><a href="/u/worker/tax-documents/11">View</a></td></tr>
<tr><td>2024 California 2nd EITC notice (Worker Copy)</td><td><a href="/u/worker/tax-documents/12">View</a></td></tr>
</table>"""

DOCS_HTML = """<table><tr><th>Document name</th><th>Description</th><th>Created on</th><th></th></tr></table>
<table><tr><th>Document</th><th>Description</th><th></th></tr>
<tr><td>I-9 Form</td><td>Waiting for company representative to sign form.</td><td><a href="/u/projects/5/I-9">View I-9 form</a></td></tr></table>
<table><tr><th>Startwork</th><th>Your signature</th><th>Company signature</th><th></th></tr>
<tr><td>Deal Memo</td><td>Viewed: Nov 12, 2026 1:49PM</td><td>No signature required</td><td><a href="/u/projects/5/startwork/71.pdf">Download</a></td></tr>
<tr><td>NDA</td><td>Not signed</td><td>No signature required</td><td><a href="/u/projects/5/startwork/72.pdf">Download</a></td></tr></table>"""

PROFILE_HTML = """<main><p>SSN:</p><p>***-**-1234</p>
<table><tr><th>Loan-Out Info</th><th>Payment Method</th><th>End of Year Tax Forms</th></tr>
<tr><td>Direct deposit: Checking</td><td><a href="#">Edit</a></td></tr>
<tr><td>Delivered digitally</td><td><a href="#">Edit</a></td></tr></table>
<div>Loan-Out Info</div><div>Loan out information to be completed.</div></main>"""


def test_parse_withholding_forms():
    w = parse.parse_withholding_forms(WITHHOLDING_HTML)
    assert [x["form"] for x in w] == ["W-4", "W-9 Form"]
    assert w[0]["download"].startswith("/encrypted-attachments/") and w[0]["edit"].endswith("/edit")
    assert w[1]["download"] == "/u/worker/W-9-form/download.pdf"


def test_parse_year_end_forms():
    y = parse.parse_year_end_forms(YEAR_END_HTML)
    assert y[0] == {"id": 11, "year": 2025, "form": "Form W-2", "copy": "Worker Copy", "href": "/u/worker/tax-documents/11"}
    assert y[1]["year"] == 2024 and y[1]["form"] == "California 2nd EITC notice"


def test_parse_project_documents():
    d = parse.parse_project_documents(DOCS_HTML)
    assert d["i9"]["status"].startswith("Waiting for company")
    assert [s["id"] for s in d["startwork"]] == [71, 72] and d["shared"] == []
    from wrapbook_cli.core.documents import _signed
    assert [_signed(s["your_signature"]) for s in d["startwork"]] == [True, False]


def test_parse_onboarding_flags():
    html = PROJECTS_HTML.replace('<h4 class="text-body-14-semibold">1st AC</h4>',
                                 '<svg data-tippy-content="Onboarding incomplete"></svg><h4>1st AC</h4>')
    assert parse.parse_onboarding_flags(html) == {111: "Onboarding incomplete", 222: None}


def test_parse_worker_profile():
    p = parse.parse_worker_profile(PROFILE_HTML)
    assert p["ssn_on_file"] is True
    assert p["items"]["Payment Method"] == "Direct deposit: Checking"
    assert p["items"]["End of Year Tax Forms"] == "Delivered digitally"
    assert p["items"]["Loan-Out Info"] == "Loan out information to be completed."


def test_cli_submit_needs_its_own_flag(runner):
    r, m, tmp = runner
    assert r.invoke(m.cli, ["config", "set", "writes_verified", "true"], obj={}).exit_code == 0
    m._session = None
    out = r.invoke(m.cli, ["timecard", "submit", "--confirm", "--project", "1", "501"], obj={})
    assert out.exit_code == 2 and "submit_verified" in out.output
