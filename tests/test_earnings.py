"""Earnings: unit tests on synthetic paystub/timecard markup, then E2E against live Wrapbook.

The fixtures are shaped like the real paystub HTML view but every name, address and
amount is made up. E2E tests need the dedicated, logged-in Chrome and do not skip;
they assert only relationships (net = gross - deductions, totals match), never print
real figures, and delete any downloaded PDF afterwards.
"""

import csv
import io
import json
import os
import shutil
import subprocess
import sys

import pytest

from wrapbook_cli.core import earnings as earn
from wrapbook_cli.core import status

# ── synthetic fixtures ───────────────────────────────────────────────────

_CARDS = """
<div class="layout-cards-paystub">
 <div class="card-paystub"><h2 class="card-paystub__title">Worker</h2>
  <address class="card-paystub__address card-paystub__address--primary">Doe, Jane<br>1 Test St<br>Nowhere, CA, 90000-0000</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Controlling employer</h2>
  <address class="card-paystub__address">Acme Films LLC<br>2 Studio Way<br>Burbank, CA, 91500-0000</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Payroll employer</h2>
  <address class="card-paystub__address">TakeOne Network Corp. DBA Wrapbook<br>3 Park Ave<br>New York, NY, 10000-0000<br>FEIN#: 00-0000000</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Project</h2><address class="card-paystub__address">Test Spot</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Worker classification</h2><address class="card-paystub__address">Employee</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Job title</h2><address class="card-paystub__address">1st AC</address></div>
</div>"""


def _two_col(title, rows):
    body = "".join(f'<tr class="table__tr"><td class="table__td">{a}</td><td class="table__td">{b}</td></tr>' for a, b in rows)
    return (f'<h2 class="text-header-24">{title}</h2><table class="table table--two-col"><thead class="table__thead">'
            f'<tr class="table__tr"><th class="table__th">Item</th><th class="table__th">Amount</th></tr></thead>'
            f'<tbody>{body}</tbody></table>')


def _stub(net, date, earnings_tbl, deductions_tbl, summary, linked):
    return f"""<html><body><main><div class="main-content__inner">
<a class="previous-page" href="/u/worker/payments">View all payments</a>
<header class="page-header"><h1 class="page-header__title">Payment overview</h1></header>
<table class="table-simple"><thead class="table-simple__thead"><th class="table-simple__th">Net pay</th>
 <th class="table-simple__th">Check date</th><th class="table-simple__th">Status</th></thead>
 <tr><td class="table-simple__td">{net}</td><td class="table-simple__td">{date}</td>
 <td class="table-simple__td"><span class="badge badge--success">Issued</span></td></tr></table>
{_CARDS}
{earnings_tbl}{deductions_tbl}
{_two_col("Summary", summary)}
<h2 class="text-header-24">Payments</h2><table class="table"><thead class="table__thead"><tr class="table__tr">
 <th class="table__th">Paid via</th><th class="table__th">Status</th><th class="table__th">Amount</th></tr></thead>
 <tbody><tr class="table__tr"><td class="table__td">Direct deposit</td>
 <td class="table__td">Deposited into account XXXXXXXXXXXXX4321 on {date}</td><td class="table__td">{net}</td></tr></tbody></table>
{_two_col("Linked items", linked)}
<p><a class="button" href="/u/worker/worker_payments/42/paystub.pdf">View PDF</a></p>
</div></main></body></html>"""


WAGE_STUB_HTML = _stub(
    "$800.00", "Nov 23, 2026",
    _two_col("Earnings", [("Gross pay", "$1,000.00")]),
    _two_col("Deductions", [("FICA - EE Social Security", "$62.00"), ("Federal Income Tax", "$80.00"),
                            ("FICA - EE Medicare", "$14.50"), ("California SDI", "$13.00"),
                            ("California State Tax", "$25.50"), ("Union Dues", "$5.00"),
                            ("Total deductions", "$200.00")]),
    [("Gross pay", "$1,000.00"), ("Total deductions", "$200.00"), ("Net pay", "$800.00")],
    [('<a href="/u/projects/111/timecards/555">Timecard Nov 8 - 14, 2026</a>', "$1,000.00")],
)

KIT_STUB_HTML = _stub(
    "$400.00", "Nov 16, 2026", "", "",
    [("Gross pay", "$400.00"), ("Total deductions", "$0.00"), ("Net pay", "$400.00")],
    [('<a href="/u/projects/111/kit-rentals/777">Kit/box fee</a>', "$200.00"),
     ('<a href="/u/projects/111/expenses/778">Other expense</a>', "$200.00")],
)

TIMECARD_HTML = """
<div class="timecard-summary" id="versioned_breakdown_payable_shift_1">
 <p class="timecard-summary__title">Mon, Nov 10</p><p class="timecard-summary__gross-wages-amt">$400.00</p>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Time Worked</p><p class="timecard-summary__item-data">11 hrs</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Rate</p><p class="timecard-summary__item-data"></p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Standard Wages</p>
  <p class="timecard-summary__item-data">$300.00 • 10 hrs @ $30.0000/h</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Overtime Wages</p>
  <p class="timecard-summary__item-data">$45.00 • 1 hrs @ $45.0000/h (1.5x)</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Meal Penalties</p><p class="timecard-summary__item-data">$55.00</p></div>
</div>
<div class="timecard-summary" id="versioned_breakdown_payable_shift_2">
 <p class="timecard-summary__title">Tue, Nov 11</p><p class="timecard-summary__gross-wages-amt">$600.00</p>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Standard Wages</p>
  <p class="timecard-summary__item-data">$300.00 • 10 hrs @ $30.0000/h</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Overtime Wages</p>
  <p class="timecard-summary__item-data">$90.00 • 2 hrs @ $45.0000/h (1.5x)</p>
  <p class="timecard-summary__item-data">$210.00 • 3 hr 30 m @ $60.0000/h (2.0x)</p></div>
</div>"""

PAGINATED_HTML = '<div class="wb-pagination" data-wb--pagination--component-total-pages-value="3"></div>'


# ── unit: parse_paystub ──────────────────────────────────────────────────


def test_parse_wage_stub():
    s = earn.parse_paystub(WAGE_STUB_HTML)
    assert (s["gross"], s["total_deductions"], s["net"], s["net_pay"]) == (1000.0, 200.0, 800.0, 800.0)
    assert s["check_date_iso"] == "2026-11-23" and s["status"] == "Issued"
    assert s["entity"] == "Acme Films LLC" and s["project"] == "Test Spot" and s["job_title"] == "1st AC"
    assert s["payroll_employer"] == "TakeOne Network Corp. DBA Wrapbook" and s["classification"] == "Employee"
    assert [d["category"] for d in s["deductions"]] == [
        "social_security", "federal_income_tax", "medicare", "state_disability", "state_income_tax", "deduction"]
    assert s["taxes_total"] == 195.0 and s["other_deductions_total"] == 5.0 and s["unitemized_deductions"] == 0.0
    assert s["earnings"] == [{"label": "Gross pay", "amount": 1000.0}]
    li = s["linked_items"][0]
    assert li["type"] == "wages" and li["project_id"] == 111 and li["item_id"] == 555
    assert (s["period_start"], s["period_end"]) == ("2026-11-08", "2026-11-14")
    assert s["check"] == {"net_matches": True, "linked_items_total": 1000.0, "linked_matches_gross": True}
    assert s["pdf"] == "/u/worker/worker_payments/42/paystub.pdf" and s["ytd"] is None


def test_parse_stub_masks_personal_data():
    s = earn.parse_paystub(WAGE_STUB_HTML)
    blob = json.dumps(s)
    assert "Doe, Jane" not in blob and "1 Test St" not in blob and "XXXX" not in blob
    assert s["payments"] == [{"method": "Direct deposit", "status": "Deposited into account ****4321 on Nov 23, 2026",
                              "account_last4": "4321", "amount": 800.0, "deposited_on": "2026-11-23"}]


def test_parse_kit_only_stub():
    s = earn.parse_paystub(KIT_STUB_HTML)
    assert s["earnings"] == [] and s["deductions"] == [] and s["taxes_total"] == 0.0
    assert [i["type"] for i in s["linked_items"]] == ["kit_rental", "expense"]
    assert s["kit_total"] == 200.0 and s["allowances_total"] == 400.0
    assert s["period_start"] is None and s["check"]["net_matches"] is True


def test_parse_empty_page():
    s = earn.parse_paystub("<html><body><p>nothing</p></body></html>")
    assert s["gross"] is None and s["net"] is None and s["linked_items"] == []


@pytest.mark.parametrize("label,cat", [
    ("Federal Income Tax", "federal_income_tax"), ("FICA - EE Social Security", "social_security"),
    ("FICA - EE Medicare", "medicare"), ("Additional Medicare", "medicare"), ("California SDI", "state_disability"),
    ("New Jersey FLI", "state_disability"), ("California State Tax", "state_income_tax"),
    ("New York City Local Tax", "local_tax"), ("Union Dues", "deduction"), ("Some Other Tax", "other_tax"),
])
def test_classify_deduction(label, cat):
    assert earn.classify_deduction(label) == cat


@pytest.mark.parametrize("label,out", [
    ("Timecard Nov 8 - 14, 2026", ("2026-11-08", "2026-11-14")),
    ("Timecard Oct 26 - Nov 1, 2026", ("2026-10-26", "2026-11-01")),
    ("Timecard Dec 28 - Jan 3, 2027", ("2026-12-28", "2027-01-03")),
    ("Timecard Dec 27, 2026 - Jan 2, 2027", ("2026-12-27", "2027-01-02")),
    ("Kit/box fee", (None, None)),
])
def test_parse_period(label, out):
    assert earn.parse_period(label) == out


def test_parse_date():
    assert earn.parse_date("Nov 05, 2026") == "2026-11-05"
    assert earn.parse_date("garbage") is None and earn.parse_date(None) is None


# ── unit: timecard wage lines ────────────────────────────────────────────


def test_wage_lines_keep_every_overtime_row():
    lines = {l["label"]: l for l in earn.wage_lines(earn.parse_timecard_wages(TIMECARD_HTML))}
    assert set(lines) == {"Regular", "Overtime 1.5x", "Overtime 2.0x", "Meal penalties"}
    assert lines["Regular"]["amount"] == 600.0 and lines["Regular"]["hours"] == 20.0
    assert lines["Overtime 1.5x"]["amount"] == 135.0 and lines["Overtime 1.5x"]["hours"] == 3.0
    assert lines["Overtime 2.0x"]["amount"] == 210.0 and lines["Overtime 2.0x"]["hours"] == 3.5
    assert lines["Meal penalties"]["amount"] == 55.0 and lines["Meal penalties"]["type"] == "meal_penalty"
    assert round(sum(l["amount"] for l in lines.values()), 2) == 1000.0


def test_detail_follows_linked_items():
    class FakeWB:
        def get_html(self, path, frame=None):
            if "/timecards/" in path:
                return TIMECARD_HTML
            raise AssertionError(path)

    st = earn.parse_paystub(WAGE_STUB_HTML)
    earn._detail(FakeWB(), st)
    assert st["check"]["detail_matches_gross"] is True and st["detail_notes"] == []
    assert [l["type"] for l in st["earnings_detail"]] == ["regular", "overtime", "meal_penalty", "overtime"]


def test_retry_transient_errors():
    calls = []

    class TargetClosedError(Exception):
        pass

    def flaky():
        calls.append(1)
        if len(calls) < 2:
            raise TargetClosedError("Target page, context or browser has been closed")
        return "ok"

    assert earn._retry(flaky) == "ok" and len(calls) == 2
    with pytest.raises(ValueError):
        earn._retry(lambda: (_ for _ in ()).throw(ValueError("real error")))


# ── unit: summary / export / files ───────────────────────────────────────


def _stubs():
    a = earn.parse_paystub(WAGE_STUB_HTML)
    a.update(payment_id=1, issued_iso="2026-11-23")
    b = earn.parse_paystub(KIT_STUB_HTML)
    b.update(payment_id=2, issued_iso="2026-11-16")
    big = earn.parse_paystub(KIT_STUB_HTML.replace("Acme Films LLC", "Big Kit Co").replace("$200.00", "$1,000.00")
                             .replace("$400.00", "$2,000.00").replace("Nov 16, 2026", "Oct 1, 2026"))
    big.update(payment_id=3, issued_iso="2026-10-01")
    return [a, b, big]


def test_summarize_totals_and_w9_flag():
    s = earn.summarize(_stubs(), 2026)
    t = s["totals"]
    assert (t["payments"], t["gross"], t["taxes"], t["net"]) == (3, 3400.0, 195.0, 3200.0)
    assert t["kit_rentals"] == 1200.0 and t["wages"] == 1000.0 and t["other_allowances"] == 1200.0
    ents = {e["entity"]: e for e in s["entities"]}
    assert ents["Acme Films LLC"]["payments"] == 2 and ents["Acme Films LLC"]["kit_rentals"] == 200.0
    assert ents["Acme Films LLC"]["w9_1099_misc"] is False
    assert ents["Big Kit Co"]["kit_rentals"] == 1000.0 and ents["Big Kit Co"]["w9_1099_misc"] is False
    assert ents["Acme Films LLC"]["projects"][0]["project"] == "Test Spot"
    assert ents["Acme Films LLC"]["by_tax"]["federal_income_tax"] == 80.0
    assert s["w9_1099_misc_entities"] == [] and s["unreconciled"] == []


def test_w9_threshold_at_exactly_2000():
    stubs = _stubs()
    stubs[2]["linked_items"][0]["amount"] = 2000.0
    s = earn.summarize(stubs, 2026)
    assert s["w9_1099_misc_entities"] == ["Big Kit Co"]


def test_export_rows_sum_to_net_and_csv():
    stubs = _stubs()
    rows = earn.export_rows(stubs)
    assert rows[0]["date"] == "2026-10-01"  # sorted by date
    by = {}
    for r in rows:
        by[r["payment_id"]] = round(by.get(r["payment_id"], 0) + r["amount"], 2)
    assert by == {1: 800.0, 2: 400.0, 3: 2000.0}
    wage = [r for r in rows if r["payment_id"] == 1]
    assert [r["kind"] for r in wage] == ["earning"] + ["tax"] * 5 + ["deduction"]
    assert wage[0]["type"] == "wages" and wage[0]["period_start"] == "2026-11-08"
    out = list(csv.DictReader(io.StringIO(earn.render_export(rows, "csv"))))
    assert list(out[0].keys()) == earn.EXPORT_COLUMNS and len(out) == len(rows)
    assert json.loads(earn.render_export(rows, "json")) == rows


def test_export_prefers_detail_lines():
    st = earn.parse_paystub(WAGE_STUB_HTML)
    st["earnings_detail"] = [{"type": "regular", "label": "Regular", "amount": 700.0},
                             {"type": "overtime", "label": "Overtime 1.5x", "amount": 300.0}]
    rows = [r for r in earn.export_rows([st]) if r["kind"] == "earning"]
    assert [r["type"] for r in rows] == ["regular", "overtime"]


def test_unitemized_deductions_kept():
    html = KIT_STUB_HTML.replace("$0.00", "$1.50").replace("Net pay</td><td class=\"table__td\">$400.00",
                                                               "Net pay</td><td class=\"table__td\">$398.50")
    st = earn.parse_paystub(html)
    assert st["unitemized_deductions"] == 1.5
    rows = earn.export_rows([st])
    assert rows[-1]["type"] == "unitemized" and round(sum(r["amount"] for r in rows), 2) == 398.5


def test_stub_filename_and_pages():
    assert earn.stub_filename({"id": 9, "issued_iso": "2026-11-23", "entity": "Stone & Feather, Inc"}) == \
        "2026-11-23-Stone-Feather-Inc-9.pdf"
    assert earn.stub_filename({"id": 9, "issued_iso": None, "entity": None}) == "undated-unknown-9.pdf"
    assert earn.total_pages(PAGINATED_HTML) == 3 and earn.total_pages("<p></p>") is None
    pays = [{"issued_iso": "2026-01-02"}, {"issued_iso": "2025-12-31"}, {"issued_iso": None}]
    assert earn.payments_for_year(pays, 2026) == [pays[0]]


def test_cli_registers_earnings_group():
    from click.testing import CliRunner

    from wrapbook_cli.cli import cli

    r = CliRunner().invoke(cli, ["earnings", "--help"])
    assert r.exit_code == 0
    for c in ("stub", "summary", "export", "stubs"):
        assert c in r.output


# ── E2E: live Wrapbook ───────────────────────────────────────────────────


def _resolve_cli(name):
    """Resolve installed CLI command; falls back to python -m for dev.

    Set env WRAPBOOK_CLI_FORCE_INSTALLED=1 to require the installed command.
    """
    force = os.environ.get("WRAPBOOK_CLI_FORCE_INSTALLED", "").strip() == "1"
    path = shutil.which(name)
    if path:
        print(f"[_resolve_cli] Using installed command: {path}")
        return [path]
    if force:
        raise RuntimeError(f"{name} not found in PATH. Install with: pip install -e .")
    module = "wrapbook_cli"
    print(f"[_resolve_cli] Falling back to: {sys.executable} -m {module}")
    return [sys.executable, "-m", module]


@pytest.fixture(scope="module")
def wb():
    from wrapbook_cli.utils import wrapbook_backend as backend

    with backend.Wrapbook() as w:
        yield w


@pytest.fixture(scope="module")
def live(wb):
    """All payments, and the most recent year that has any (env WRAPBOOK_TEST_YEAR overrides)."""
    pays = earn.all_payments(wb)
    assert pays, "No payments in Wrapbook"
    years = sorted({int(p["issued_iso"][:4]) for p in pays if p.get("issued_iso")})
    year = int(os.environ.get("WRAPBOOK_TEST_YEAR") or years[-1])
    in_year = earn.payments_for_year(pays, year)
    assert in_year, f"No payments in {year}"
    print(f"\n  payments={len(pays)} year={year} in_year={len(in_year)}")
    return {"payments": pays, "year": year, "in_year": in_year}


@pytest.fixture(scope="module")
def wage_stub(wb, live):
    """A real stub with itemised taxes, found by walking the year's payments."""
    for p in live["in_year"]:
        st = earn.paystub(wb, p["id"], detail=True)
        if st["deductions"]:
            return st
    raise AssertionError("No paystub with itemised deductions in the year")


class TestLive:
    def test_all_payments_matches_status_list(self, wb, live):
        legacy = status.payments(wb, None, max_pages=1000)
        assert {p["id"] for p in legacy} == {p["id"] for p in live["payments"]}
        assert all(p["paystub"] for p in live["payments"])

    def test_real_stub_reconciles(self, wage_stub):
        st = wage_stub
        assert st["gross"] and st["net"] is not None and st["entity"] and st["project"]
        assert st["check_date_iso"] and st["linked_items"]
        assert abs(st["gross"] - st["taxes_total"] - st["other_deductions_total"] - st["unitemized_deductions"]
                   - st["net"]) <= 0.02
        assert abs(st["gross"] - st["total_deductions"] - st["net"]) <= 0.02
        assert st["net"] == st["net_pay"]
        assert {"federal_income_tax", "social_security", "medicare"} <= {d["category"] for d in st["deductions"]}
        assert st["check"]["linked_matches_gross"] is True and st["check"]["detail_matches_gross"] is True

    def test_real_stub_is_masked(self, wage_stub):
        blob = json.dumps(wage_stub)
        assert "XXXX" not in blob and "XXX-XX" not in blob
        for p in wage_stub["payments"]:
            assert p["account_last4"] is None or len(p["account_last4"]) == 4

    def test_summary_matches_payments_list(self, wb, live):
        s = earn.earnings_summary(wb, live["year"])
        list_net = round(sum(p["net_pay"] or 0 for p in live["in_year"]), 2)
        assert s["totals"]["payments"] == len(live["in_year"])
        assert abs(s["totals"]["net"] - list_net) <= 0.01 and s["matches_payments_list"]
        assert abs(sum(e["net"] for e in s["entities"]) - s["totals"]["net"]) <= 0.02
        assert abs(s["totals"]["gross"] - s["totals"]["total_deductions"] - s["totals"]["net"]) <= 0.02 * len(live["in_year"])
        assert s["unreconciled"] == []
        for e in s["entities"]:
            assert e["w9_1099_misc"] == (e["kit_rentals"] >= earn.W9_KIT_THRESHOLD)

    def test_pdf_download(self, wb, live, tmp_path):
        try:
            for p in live["in_year"][:2]:
                r = earn.download_pdf(wb, p["id"], str(tmp_path / earn.stub_filename(p)))
                with open(r["path"], "rb") as f:
                    assert f.read(5) == b"%PDF-"
        finally:
            shutil.rmtree(tmp_path, ignore_errors=True)


class TestEarningsCLI:
    CLI_BASE = _resolve_cli("wrapbook-cli")

    def _run(self, args, home, check=True):
        env = dict(os.environ, WRAPBOOK_CLI_HOME=str(home))
        env.pop("WRAPBOOK_CLI_SESSION", None)
        return subprocess.run(self.CLI_BASE + args, capture_output=True, text=True, check=check, env=env)

    def test_cli_stub_json(self, tmp_path, wage_stub):
        d = json.loads(self._run(["--json", "earnings", "stub", str(wage_stub["payment_id"])], tmp_path).stdout)
        assert d["payment_id"] == wage_stub["payment_id"] and d["net"] == wage_stub["net"]
        assert d["earnings_detail"] and d["check"]["net_matches"] is True

    def test_cli_export_json(self, tmp_path, live):
        out = tmp_path / "earnings.json"
        try:
            info = json.loads(self._run(["--json", "earnings", "export", "--year", str(live["year"]),
                                         "--format", "json", "-o", str(out)], tmp_path).stdout)
            assert info["payments"] == len(live["in_year"])
            rows = json.loads(out.read_text())
            by = {}
            for r in rows:
                by[r["payment_id"]] = by.get(r["payment_id"], 0) + r["amount"]
            for p in live["in_year"]:
                assert abs(by[p["id"]] - p["net_pay"]) <= 0.02
        finally:
            shutil.rmtree(tmp_path, ignore_errors=True)

    def test_cli_stubs_downloads_year(self, tmp_path, live):
        out = tmp_path / "pdfs"
        try:
            d = json.loads(self._run(["--json", "earnings", "stubs", "--year", str(live["year"]), "-o", str(out)],
                                     tmp_path).stdout)
            assert len(d) == len(live["in_year"]) and not any(x["skipped"] for x in d)
            names = sorted(os.listdir(out))
            assert len(names) == len(live["in_year"])
            for n in names:
                assert n.startswith(f"{live['year']}-") and n.endswith(".pdf")
                with open(out / n, "rb") as f:
                    assert f.read(5) == b"%PDF-"
            again = json.loads(self._run(["--json", "earnings", "stubs", "--year", str(live["year"]), "-o", str(out)],
                                         tmp_path).stdout)
            assert all(x["skipped"] for x in again)
        finally:
            shutil.rmtree(tmp_path, ignore_errors=True)

    def test_cli_bad_payment_is_clean_error(self, tmp_path):
        r = self._run(["--json", "earnings", "stub", "1"], tmp_path, check=False)
        assert r.returncode != 0 and "Traceback" not in r.stderr
        assert "error" in json.loads(r.stdout)
