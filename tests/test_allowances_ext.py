"""Allowances/expenses beyond kit fees: unit tests on synthetic markup, then E2E on live Wrapbook.

E2E has no skips. Every fill is a dry run on the draft timecard, and each test
re-reads the draft (gross + allowance count) to prove nothing was saved.
"""

import json
import os
import subprocess

import pytest
from click.testing import CliRunner

from wrapbook_cli.commands.allowances_ext import crewcall_mileage
from wrapbook_cli.core import allowances_ext as ax
from wrapbook_cli.core import projects
from tests.test_full_e2e import _resolve_cli

# ── synthetic fixtures (shaped like Wrapbook's modal markup) ─────────────

_REQ = '<span class="form-input__required"><span class="visually-hidden">This field is required</span></span>'

MILEAGE_FORM = f"""
<turbo-frame id="modal_frame"><form class="modal-expense" action="/u/projects/111/mileages" method="post">
<input type="hidden" name="authenticity_token" value="tok">
<dialog class="modal"><div class="modal__inner">
 <div class="modal__header"><h2 id="modal-title">Add Mileage</h2></div>
 <div class="modal__alert"><p>Mileage reimbursement is <strong>NOT taxable</strong>.</p></div>
 <div class="modal__content"><div class="modal-expense__content">
  <p>A Mileage expense is payment for miles driven.</p>
  <label class="form-input__label form-input__label--required" for="loc">Work location{_REQ}</label>
  <input type="text" disabled readonly value="">
  <select id="loc" name="payable_mileage[project_worker_location_id]">
    <option value="10">Springfield, ZZ, US</option><option value="11">Shelbyville, ZZ, US</option></select>
  <label class="form-input__label form-input__label--required" for="mileage_date">Date of expense{_REQ}</label>
  <div class="flatpickr" data-flatpickr='{{"dateFormat":"Y-m-d","wrap":true,"minDate":"2026-11-14","maxDate":"2026-11-20"}}'>
   <input id="mileage_date" name="payable_mileage[date]" type="text" value="2026-11-20"></div>
  <input type="hidden" name="payable_mileage[rate_id]" value="5">
  <label class="form-input__label form-input__label--required" for="cnt">Number of miles{_REQ}</label>
  <input id="cnt" type="text" name="payable_mileage[detail_attributes][mileage_count]">
  <label class="form-input__label" for="mileage_rate">Standard mileage rate</label>
  <input id="mileage_rate" disabled data-mileage-rates='{{"default":"70.0","sag_aftra":30.0}}'
         name="payable_mileage[detail_attributes][mileage_rate]" value="0.700">
  <label class="form-input__label" for="mileage_amount">Total amount</label>
  <input id="mileage_amount" disabled name="payable_mileage[amount]" value="0.00">
  <div class="file-input"><div class="file-input__label">Mileage log{_REQ}</div>
   <input type="hidden" name="payable_mileage[append_files][]" value="">
   <input type="file" multiple name="payable_mileage[append_files][]"></div>
  <p class="form-input__hint"><a href="https://static.example/mileage.pdf">Download template</a></p>
 </div></div>
 <div class="modal__footer"><button type="submit" name="payables_submission_id" value="501">Save</button></div>
</div></dialog></form></turbo-frame>"""

PER_DIEM_FORM = f"""
<form class="modal-expense" action="/u/projects/111/meal-per-diems" method="post">
 <h2 id="modal-title">Add Per diem</h2>
 <label class="form-input__label form-input__label--required" for="d">Date of expense{_REQ}</label>
 <div data-flatpickr='{{"minDate":"2026-11-14","maxDate":"2026-11-20"}}'><input id="d" name="payable_meal_per_diem[date]" value="2026-11-20"></div>
 <label class="form-input__label form-input__label--required" for="u">Units{_REQ}<button type="button"><span class="visually-hidden">More information</span></button></label>
 <input id="u" type="number" step="1" min="1" name="payable_meal_per_diem[units]" value="1">
 <label class="form-input__label form-input__label--required" for="a">Amount per unit{_REQ}</label>
 <input id="a" type="text" name="payable_meal_per_diem[unit_amount]" value="0.0">
 <label class="form-input__label" for="t">Per Diem Type</label>
 <select id="t" name="payable_meal_per_diem[per_diem_type]"><option selected value="Meals &amp; Incidentals">Meals &amp; Incidentals</option></select>
 <input type="hidden" name="payable_meal_per_diem[detail_attributes][taxable]" value="true">
 <label class="form-input__label" for="n">Notes</label><textarea id="n" name="payable_meal_per_diem[notes]"></textarea>
 <div class="file-input"><div class="file-input__label">Attachments</div>
  <input type="file" name="payable_meal_per_diem[append_files][]"></div>
 <button type="submit" name="payables_submission_id" value="501">Save</button>
</form>"""

EDIT_FORM = """
<form class="modal-expense" action="/u/projects/111/expenses/77" method="post">
 <input type="hidden" name="_method" value="patch"><h2 id="modal-title">Edit Expense</h2>
 <input name="payable_expense[date]" value="2026-11-02"><input type="hidden" name="payable_expense[units]" value="1">
 <input name="payable_expense[unit_amount]" value="12.5"><textarea name="payable_expense[notes]">Parking</textarea>
 <button type="submit" name="payables_submission_id" value="502">Save</button></form>"""


def _view(title, rows, footer_total, extra=""):
    tables = "".join(
        f'<table class="table-modal-expense"><thead><tr>{"".join(f"<th>{h}</th>" for h, _ in r)}</tr></thead>'
        f'<tbody><tr>{"".join(f"<td>{v}</td>" for _, v in r)}</tr></tbody></table>' for r in rows)
    return (f'<turbo-frame id="modal_frame"><dialog class="modal"><h2 id="modal-title">{title}</h2>'
            f'<div class="modal__content"><span>{tables}</span></div><div class="modal__footer">'
            f'<div><p class="modal-expense__total">Total amount</p><p class="modal-expense__amt">{footer_total}</p></div>'
            f'{extra}</div></dialog></turbo-frame>')


MILEAGE_VIEW = _view("View Mileage", [
    [("Date of expense", "Feb 25, 2026"), ("Number of miles", "111.0 miles")],
    [("Mileage rate", "67.0 cents / mile"),
     ("Mileage log attachment", '<p><a href="/rails/active_storage/blobs/redirect/x/log.pdf">log.pdf</a></p>')],
    [("Work location", "1 Test St, Springfield, ZZ, US")], [("Status", "Paid")],
    [("Payment", '<a href="/u/worker/worker_payments/42/paystub">#00000042</a>')]], "$74.37")

PER_DIEM_VIEW = _view("View Per diem", [
    [("Date of expense", "Aug 28, 2026"),
     ("Daily amount", '$60.00<p class="form-input__hint">$40.00 non-taxable <button><span class="visually-hidden">'
                      '%{amount} non-taxable</span></button><br>$20.00 taxable</p>')],
    [("Per diem type", "Meals &amp; Incidentals")], [("Notes", "Travel day")], [("Status", "Submitted")],
    [("Payment", "Not processed")]], "$60.00")

DECLINED_VIEW = _view("View Other expense", [
    [("Date of expense", "Oct 31, 2026"), ("Amount", "$1,025.00")], [("Notes", "Camera rental")],
    [("Status", "Declined")], [("Reason", "<p>Duplicate entry.</p>")], [("Payment", "Not processed")]],
    "$1,025.00",
    '<a href="/u/projects/111/expenses/77/edit">Edit</a><form action="/u/projects/111/expenses/77" method="post">'
    '<input type="hidden" name="_method" value="delete"><button>Delete</button></form>')

MILEAGE_CSV = """JOB NAME,PROD. COMPANY,
Spot,Acme,

SHOOT DAY 01,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/16/26,,0.0,8:00 AM,1:00 PM,1:30 PM,0.5,7:30 PM,7:30 PM,0.0,7:30 PM,0.0

CHARGEABLE MILEAGE,,RATE PER MILE:,0.70
START LOCATION,END LOCATION,MILES,INCOME
Home,Stage,6.5,4.55
Stage,Home,6.6,4.62
TOTAL:,,13.1,9.17

SHOOT DAY 02,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/17/26,,0.0,7:00 AM,12:00 PM,1:00 PM,1.0,6:00 PM,6:30 PM,0.5,9:00 PM,0.0
"""

# ── kinds ────────────────────────────────────────────────────────────────


@pytest.mark.parametrize("raw,kind", [
    ("mileage", "mileage"), ("mileages", "mileage"), ("Other", "expense"), ("meal_per_diems", "per-diem"),
    ("cell-phone-allowances", "cell-phone"), ("Living Allowance", "living"), ("kit-rentals", "kit"),
])
def test_resolve_kind(raw, kind):
    assert ax.resolve_kind(raw) == kind


def test_resolve_kind_unknown():
    with pytest.raises(ax.AllowanceError):
        ax.resolve_kind("yacht")


def test_kind_from_route_query():
    assert ax.kind_from_route("meal-per-diems", {"taxable": "true"}) == "per-diem-taxable"
    assert ax.kind_from_route("meal-per-diems", {}) == "per-diem"
    assert ax.kind_from_route("wardrobes", {"wardrobe_type": "cleaning"}) == "wardrobe-cleaning"
    assert ax.kind_from_route("wardrobes", {"wardrobe_type": "allowance"}) == "wardrobe"


def test_new_form_path():
    p = ax.new_form_path(111, 501, "2026-11-14", "wardrobe-cleaning", "2026-11-18")
    assert p.startswith("/u/projects/111/wardrobes/new?")
    assert "date=2026-11-18&end_date=2026-11-18&payables_submission_id=501&start_date=2026-11-14" in p
    assert p.endswith("wardrobe_type=cleaning")


# ── build_allowance ──────────────────────────────────────────────────────


def test_build_units_kind():
    v = ax.build_allowance("living", "2026-11-18", units=3, amount=45.556, notes=" hotel ")
    assert (v["units"], v["unit_amount"], v["total"], v["notes"]) == (3, 45.56, 136.67, "hotel")
    assert v["model"] == "payable_living_allowance" and v["miles"] is None


def test_build_defaults_one_unit():
    assert ax.build_allowance("cell-phone", "2026-11-18", amount=10)["units"] == 1


def test_build_expense(tmp_path):
    r = tmp_path / "receipt.pdf"
    r.write_bytes(b"%PDF")
    v = ax.build_allowance("expense", "2026-11-18", amount=12.5, files=[str(r)])
    assert (v["units"], v["total"], v["files"]) == (1, 12.5, [str(r)])


def test_build_mileage(tmp_path):
    log = tmp_path / "log.pdf"
    log.write_bytes(b"x")
    v = ax.build_allowance("mileage", "2026-11-18", miles=42.456, files=[str(log)])
    assert v["miles"] == 42.46 and v["total"] is None and v["unit_amount"] is None


def test_build_mileage_without_log_warns_only_when_allowed():
    with pytest.raises(ax.AllowanceError, match="mileage log"):
        ax.build_allowance("mileage", "2026-11-18", miles=10)
    v = ax.build_allowance("mileage", "2026-11-18", miles=10, allow_missing_files=True)
    assert v["warnings"] and "mileage log" in v["warnings"][0]


def test_build_mileage_notes_dropped(tmp_path):
    v = ax.build_allowance("mileage", "2026-11-18", miles=5, notes="x", allow_missing_files=True)
    assert v["notes"] == "" and any("no notes" in w for w in v["warnings"])


@pytest.mark.parametrize("kwargs,msg", [
    (dict(kind="meal", date="2026-11-18"), "needs --amount"),
    (dict(kind="meal", date="2026-11-18", amount=-5), "positive"),
    (dict(kind="meal", date="2026-11-18", amount=5, units=1.5), "whole number"),
    (dict(kind="meal", date="11/18/2026", amount=5), "YYYY-MM-DD"),
    (dict(kind="meal", date="2026-11-21", amount=5, week_start="2026-11-14"), "outside"),
    (dict(kind="meal", date="2026-11-13", amount=5, week_start="2026-11-14"), "outside"),
    (dict(kind="mileage", date="2026-11-18"), "needs --miles"),
    (dict(kind="mileage", date="2026-11-18", miles=5, amount=1), "--miles only"),
    (dict(kind="expense", date="2026-11-18", amount=5, units=2, allow_missing_files=True), "units at 1"),
    (dict(kind="expense", date="2026-11-18", amount=5), "receipt"),
    (dict(kind="car", date="2026-11-18", amount=5, files=["/nonexistent/x.pdf"]), "not found"),
    (dict(kind="kit", date="2026-11-18", amount=5), "kit list"),
])
def test_build_rejects(kwargs, msg):
    with pytest.raises(ax.AllowanceError, match=msg):
        ax.build_allowance(**kwargs)


def test_allowance_error_is_kit_error():
    from wrapbook_cli.core.allowances import KitError

    assert issubclass(ax.AllowanceError, KitError)


# ── parsers ──────────────────────────────────────────────────────────────


def test_parse_mileage_form():
    f = ax.parse_allowance_form(MILEAGE_FORM)
    assert f["found"] and f["title"] == "Add Mileage" and f["action"] == "/u/projects/111/mileages"
    assert (f["project_id"], f["route"], f["allowance_id"], f["method"]) == (111, "mileages", None, "POST")
    assert f["model"] == "payable_mileage" and f["submission_id"] == 501
    assert (f["date_min"], f["date_max"]) == ("2026-11-14", "2026-11-20")
    by = {x["key"]: x for x in f["fields"]}
    assert by["mileage_count"]["required"] and by["mileage_count"]["label"] == "Number of miles"
    assert by["mileage_rate"]["disabled"] and by["amount"]["disabled"]
    assert by["project_worker_location_id"]["value"] == "10" and len(by["project_worker_location_id"]["options"]) == 2
    assert by["date"]["value"] == "2026-11-20" and by["date"]["label"] == "Date of expense"
    assert f["attachments"]["required"] and f["attachments"]["label"] == "Mileage log"
    assert f["attachments"]["template"].endswith("mileage.pdf") and f["attachments"]["multiple"]
    assert f["mileage_rates"]["sag_aftra"] == 30.0
    assert "NOT taxable" in f["banner"] and f["description"].startswith("A Mileage")


def test_parse_per_diem_form():
    f = ax.parse_allowance_form(PER_DIEM_FORM)
    by = {x["key"]: x for x in f["fields"]}
    assert by["units"]["label"] == "Units" and by["units"]["required"]
    assert by["taxable"]["value"] == "true" and by["per_diem_type"]["value"] == "Meals & Incidentals"
    assert not by["notes"]["required"] and not f["attachments"]["required"]


def test_parse_edit_form():
    f = ax.parse_allowance_form(EDIT_FORM)
    assert f["method"] == "PATCH" and f["allowance_id"] == 77 and f["submission_id"] == 502
    assert {x["key"]: x["value"] for x in f["fields"]}["notes"] == "Parking"


def test_parse_form_missing():
    assert ax.parse_allowance_form("<html><body>nope</body></html>") == {"found": False}


def test_parse_mileage_view():
    v = ax.parse_allowance_view(MILEAGE_VIEW)
    assert v["type"] == "Mileage" and v["date"] == "Feb 25, 2026" and v["miles"] == 111.0
    assert v["mileage_rate_per_mile"] == 0.67 and v["total"] == 74.37 and v["status"] == "Paid"
    assert v["attachments"] == [{"name": "log.pdf", "href": "/rails/active_storage/blobs/redirect/x/log.pdf"}]
    assert v["payment"] == "#00000042" and v["paystub"] == "/u/worker/worker_payments/42/paystub"
    assert not v["editable"] and v["delete_url"] is None


def test_parse_per_diem_view_split():
    v = ax.parse_allowance_view(PER_DIEM_VIEW)
    assert v["amount"] == 60.0 and v["non_taxable"] == 40.0 and v["taxable_amount"] == 20.0
    assert v["per_diem_type"] == "Meals & Incidentals" and v["notes"] == "Travel day"
    assert v["fields"]["Daily amount"] == "$60.00"


def test_parse_declined_view_edit_delete():
    v = ax.parse_allowance_view(DECLINED_VIEW)
    assert v["status"] == "Declined" and v["reason"] == "Duplicate entry." and v["amount"] == 1025.0
    assert v["edit_url"] == "/u/projects/111/expenses/77/edit" and v["delete_url"] == "/u/projects/111/expenses/77"
    assert v["editable"]


@pytest.mark.parametrize("href,ref", [
    ("/u/projects/1/expenses/5/edit", {"project_id": 1, "route": "expenses", "allowance_id": 5, "kind": "expense"}),
    ("/u/projects/2/mileages/9", {"project_id": 2, "route": "mileages", "allowance_id": 9, "kind": "mileage"}),
    ("/u/projects/3/work/4", {"project_id": 3, "route": "work", "allowance_id": 4, "kind": None}),
    ("", None),
])
def test_allowance_ref(href, ref):
    assert ax.allowance_ref(href) == ref


def test_crewcall_mileage():
    days = crewcall_mileage(MILEAGE_CSV)
    assert len(days) == 1
    d = days[0]
    assert (d["date"], d["label"], d["miles"], d["rate_per_mile"]) == ("2026-11-16", "Shoot Day 01", 13.1, 0.70)
    assert [leg["from"] for leg in d["legs"]] == ["Home", "Stage"]


# ── CLI (no browser) ─────────────────────────────────────────────────────


@pytest.fixture
def runner(tmp_path, monkeypatch):
    monkeypatch.setenv("WRAPBOOK_CLI_SESSION", str(tmp_path / "session.json"))
    monkeypatch.delenv("WRAPBOOK_ALLOW_UNVERIFIED", raising=False)
    monkeypatch.setenv("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")  # nothing listens: no live writes possible
    import wrapbook_cli.cli as m

    monkeypatch.setattr(m, "_session", None)
    return CliRunner(), m, tmp_path


def test_cli_commands_registered(runner):
    r, m, _ = runner
    out = r.invoke(m.cli, ["allowance", "--help"], obj={}).output
    for c in ("add", "list", "show", "form", "types"):
        assert c in out
    assert "crewcall-mileage" in r.invoke(m.cli, ["import", "--help"], obj={}).output


def test_cli_add_apply_is_gated(runner, tmp_path):
    r, m, _ = runner
    rec = tmp_path / "r.pdf"
    rec.write_bytes(b"x")
    out = r.invoke(m.cli, ["allowance", "add", "--kind", "expense", "--date", "2026-11-18", "--amount", "5",
                           "--file", str(rec), "--apply", "--project", "1", "--timecard", "501"], obj={})
    assert out.exit_code == 2 and "not been verified" in out.output


def test_cli_add_bad_input_is_clean_json_error(runner):
    r, m, _ = runner
    out = r.invoke(m.cli, ["--json", "allowance", "add", "--kind", "yacht", "--date", "2026-11-18", "--amount", "5",
                           "--project", "1", "--timecard", "501"], obj={})
    assert out.exit_code == 1 and json.loads(out.output)["error"] == "AllowanceError"
    out = r.invoke(m.cli, ["--json", "allowance", "add", "--kind", "meal", "--date", "2026-11-18", "--amount", "5",
                           "--rate", "6", "--project", "1", "--timecard", "501"], obj={})
    assert out.exit_code == 1


def test_cli_import_crewcall_mileage_preview(runner, tmp_path):
    r, m, _ = runner
    p = tmp_path / "Report.csv"
    p.write_text(MILEAGE_CSV)
    out = r.invoke(m.cli, ["--json", "import", "crewcall-mileage", str(p)], obj={})
    assert out.exit_code == 0, out.output
    data = json.loads(out.output)
    assert [(e["date"], e["miles"]) for e in data["entries"]] == [("2026-11-16", 13.1)]
    assert data["checked"] == [] and data["entries"][0]["warnings"]


# ── E2E: live Wrapbook (dry runs only) ───────────────────────────────────

from tests import live_targets  # noqa: E402

T = live_targets.get()
DRAFT = tuple(T["draft"])

E2E_KINDS = [
    ("per-diem", dict(units=2, amount=30, notes="CLI dry run")),
    ("per-diem-taxable", dict(units=1, amount=80)),
    ("mileage", dict(miles=42.5)),
    ("wardrobe", dict(units=1, amount=25, notes="CLI dry run")),
    ("wardrobe-cleaning", dict(units=2, amount=15)),
    ("car", dict(units=3, amount=50)),
    ("cell-phone", dict(units=1, amount=10)),
    ("computer", dict(units=1, amount=20)),
    ("living", dict(units=4, amount=60)),
    ("meal", dict(units=1, amount=20)),
    ("expense", dict(amount=12.34, notes="Parking")),
    ("kit", dict(units=1, amount=100, notes="Monitor kit")),
]


@pytest.fixture(scope="module")
def wb():
    from wrapbook_cli.utils import wrapbook_backend as backend

    with backend.Wrapbook() as w:
        yield w


@pytest.fixture(scope="module")
def draft(wb):
    pid, sid = DRAFT
    form = projects.timecard_form(wb, pid, sid)
    assert form["editable"] and form["week_start"], f"timecard {sid} is not a draft any more"
    return {"pid": pid, "sid": sid, "week_start": form["week_start"], "types": form["allowance_types"]}


def _snapshot(wb, pid, sid):
    gross = next(s["gross"] for s in projects.project_details(wb, pid)["submissions"] if s["id"] == sid)
    return gross, len(projects.timecard(wb, pid, sid)["allowances"])


@pytest.fixture
def receipt(tmp_path):
    p = tmp_path / "receipt.txt"
    p.write_text("synthetic receipt\n")
    return str(p)


class TestLiveForms:
    def test_every_enabled_type_is_known(self, draft):
        from wrapbook_cli.commands.allowances_ext import _q

        kinds = {ax.kind_from_route(t["kind"], _q(t["url"])) for t in draft["types"]}
        assert {"per-diem", "per-diem-taxable", "mileage", "wardrobe", "wardrobe-cleaning", "expense"} <= kinds

    @pytest.mark.parametrize("kind", [k for k, _ in E2E_KINDS])
    def test_new_form_shape(self, wb, draft, kind):
        f = ax.new_form(wb, draft["pid"], draft["sid"], draft["week_start"], kind, draft["week_start"])
        spec = ax.KINDS[kind]
        assert f["found"] and f["model"] == spec["model"] and f["submission_id"] == draft["sid"]
        assert f["date_min"] == draft["week_start"]
        by = {x["key"]: x for x in f["fields"]}
        assert by["date"]["required"] and by["project_worker_location_id"]["required"]
        if spec["entry"] == "miles":
            assert by["mileage_count"]["required"] and by["amount"]["disabled"]
            assert f["attachments"]["required"]
        else:
            assert by["unit_amount"]["required"]
        if kind == "expense":
            assert by["units"]["type"] == "hidden" and f["attachments"]["required"]

    @pytest.mark.parametrize("kind,kw", E2E_KINDS)
    def test_dry_run_fill_leaves_draft_unchanged(self, wb, draft, kind, kw, receipt):
        pid, sid, ws = draft["pid"], draft["sid"], draft["week_start"]
        before = _snapshot(wb, pid, sid)
        from datetime import date, timedelta
        day = (date.fromisoformat(ws) + timedelta(days=2)).isoformat()
        v = ax.build_allowance(kind, day, week_start=ws, files=[receipt], **kw)
        res = ax.fill_allowance(wb, pid, sid, ws, kind, v)
        model = ax.KINDS[kind]["model"]
        fd = dict((k, x) for k, x in res["form_data"] if not k.endswith("[]"))
        assert res["applied"] is False and fd[f"{model}[date]"] == day
        assert any(k == f"{model}[append_files][]" and "receipt.txt" in x for k, x in res["form_data"])
        if kind == "mileage":
            assert fd[f"{model}[detail_attributes][mileage_count]"] == "42.5"
            rate = float(res["mileage_rate"])
            assert rate > 0 and res["mileage_amount"] == pytest.approx(round(42.5 * rate, 2), abs=0.01)
        else:
            assert float(fd[f"{model}[unit_amount]"]) == pytest.approx(v["unit_amount"])
            assert float(fd[f"{model}[units]"]) == v["units"]
            assert res["total_display"].replace("$", "").replace(",", "") == f"{v['total']:.2f}"
        if kind.startswith("per-diem"):
            assert fd[f"{model}[detail_attributes][taxable]"] == ("true" if kind.endswith("taxable") else "false")
        if kind.startswith("wardrobe"):
            assert fd[f"{model}[detail_attributes][wardrobe_type]"] == ("cleaning" if "cleaning" in kind else "allowance")
        if "notes" in kw:
            assert fd[f"{model}[notes]"] == kw["notes"]
        assert _snapshot(wb, pid, sid) == before

    def test_fill_rejects_unknown_location(self, wb, draft, receipt):
        from wrapbook_cli.utils.wrapbook_backend import WrapbookError

        before = _snapshot(wb, draft["pid"], draft["sid"])
        v = ax.build_allowance("meal", draft["week_start"], amount=5, location="Atlantis-nowhere")
        with pytest.raises(WrapbookError, match="not offered"):
            ax.fill_allowance(wb, draft["pid"], draft["sid"], draft["week_start"], "meal", v)
        assert _snapshot(wb, draft["pid"], draft["sid"]) == before


class TestLiveReads:
    def test_kit_view(self, wb):
        pid, kid = T["kit"]
        v = ax.show(wb, pid, "kit", kid)
        assert v["type"] == "Kit/box fee" and v["total"] > 0 and v["status"]
        assert v["items"] is not None

    def test_list_matches_timecard_rows(self, wb):
        for pid, sid in [tuple(T["paid"][0]), tuple(T["allowances"])]:
            items = ax.list_on_timecard(wb, pid, sid)
            assert items
            for a in items:
                assert a["kind"] in ax.KINDS and a["total"] == a["row"]["total"]
                assert a["status"] == a["row"]["status"]

    def test_non_kit_views(self, wb):
        items = ax.list_on_timecard(wb, *T["allowances"])
        assert items
        for a in items:
            assert a["kind"] in ax.KINDS and a["total"] == a["row"]["total"] and a["work_location"]
        for exp in (a for a in items if a["kind"] == "expense"):
            assert exp["amount"] == exp["total"]


class TestCLISubprocess:
    CLI_BASE = _resolve_cli("wrapbook-cli")

    def _run(self, args, home, check=True, env_extra=None):
        env = dict(os.environ, WRAPBOOK_CLI_HOME=str(home), **(env_extra or {}))
        env.pop("WRAPBOOK_CLI_SESSION", None)
        env.pop("WRAPBOOK_ALLOW_UNVERIFIED", None)
        return subprocess.run(self.CLI_BASE + args, capture_output=True, text=True, check=check, env=env)

    def test_add_mileage_dry_run_json(self, wb, draft, tmp_path, receipt):
        before = _snapshot(wb, draft["pid"], draft["sid"])
        data = json.loads(self._run(["--json", "allowance", "add", "--kind", "mileage", "--date", draft["week_start"],
                                     "--miles", "10", "--file", receipt, "--project", str(draft["pid"]),
                                     "--timecard", str(draft["sid"])], tmp_path).stdout)
        assert data["applied"] is False and data["allowance"]["miles"] == 10 and data["mileage_amount"] > 0
        assert _snapshot(wb, draft["pid"], draft["sid"]) == before

    def test_list_json(self, tmp_path):
        pid, sid = T["allowances"]
        data = json.loads(self._run(["--json", "allowance", "list", str(sid), "--project", str(pid)], tmp_path).stdout)
        assert data and all(a["kind"] in ax.KINDS for a in data)

    def test_show_json(self, tmp_path):
        pid, kid = T["kit"]
        data = json.loads(self._run(["--json", "allowance", "show", "kit", str(kid), "--project", str(pid)],
                                    tmp_path).stdout)
        assert data["total"] > 0

    def test_apply_is_gated(self, tmp_path, draft, receipt):
        r = self._run(["allowance", "add", "--kind", "meal", "--date", draft["week_start"], "--amount", "5",
                       "--apply", "--project", str(draft["pid"]), "--timecard", str(draft["sid"])], tmp_path,
                      check=False, env_extra={"WRAPBOOK_CDP_URL": "http://127.0.0.1:9"})
        assert r.returncode == 2 and "not been verified" in r.stderr

    def test_import_crewcall_mileage_real_sample(self, tmp_path, draft):
        sample = os.path.join(os.path.dirname(__file__), "fixtures", "crewcall_report.csv")
        data = json.loads(self._run(["--json", "import", "crewcall-mileage", sample, "--check", "--project",
                                     str(draft["pid"]), "--timecard", str(draft["sid"])], tmp_path).stdout)
        assert data["entries"] and all(e["miles"] > 0 for e in data["entries"])
        assert len(data["checked"]) + len(data["skipped"]) == len(data["entries"])

    def test_import_crewcall_mileage_in_week_check(self, wb, tmp_path, draft):
        from datetime import date, timedelta
        d = date.fromisoformat(draft["week_start"]) + timedelta(days=1)
        csv_text = MILEAGE_CSV.replace("11/16/26", d.strftime("%m/%d/%y"))
        p = tmp_path / "Report.csv"
        p.write_text(csv_text)
        before = _snapshot(wb, draft["pid"], draft["sid"])
        data = json.loads(self._run(["--json", "import", "crewcall-mileage", str(p), "--check", "--project",
                                     str(draft["pid"]), "--timecard", str(draft["sid"])], tmp_path).stdout)
        assert [c["date"] for c in data["checked"]] == [d.isoformat()] and data["checked"][0]["wrapbook_total"] > 0
        assert _snapshot(wb, draft["pid"], draft["sid"]) == before
