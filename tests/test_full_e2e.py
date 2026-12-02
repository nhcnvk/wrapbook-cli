"""E2E tests against the real Wrapbook, through the dedicated logged-in Chrome.

No skips: if the browser isn't running or isn't logged in, these fail. Writes are
exercised only as dry runs on the real form, and each one re-reads the draft to
prove nothing was saved.
"""

import csv
import io
import json
import os
import shutil
import subprocess
import sys

import pytest

from wrapbook_cli.core import parse, projects, status
from wrapbook_cli.core import timecard as tc
from wrapbook_cli.core.importers import crewcall_to_days, parse_crewcall_report
from wrapbook_cli.utils import wrapbook_backend as backend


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


# ── live targets ─────────────────────────────────────────────────────────


@pytest.fixture(scope="module")
def wb():
    with backend.Wrapbook() as w:
        yield w


@pytest.fixture(scope="module")
def targets(wb):
    """Find a draft timecard and a filled one across current projects (or use env overrides)."""
    env = {k: os.environ.get(k) for k in ("WRAPBOOK_TEST_PROJECT", "WRAPBOOK_TEST_TIMECARD", "WRAPBOOK_TEST_FILLED")}
    found = {"draft": None, "filled": None}
    if env["WRAPBOOK_TEST_PROJECT"] and env["WRAPBOOK_TEST_TIMECARD"]:
        found["draft"] = (int(env["WRAPBOOK_TEST_PROJECT"]), int(env["WRAPBOOK_TEST_TIMECARD"]))
    for p in projects.list_projects(wb)["current"]:
        if found["draft"] and found["filled"]:
            break
        for s in projects.project_details(wb, p["id"])["submissions"]:
            if s["editable"] and not found["draft"]:
                found["draft"] = (p["id"], s["id"])
            if s["days"] and not found["filled"]:
                found["filled"] = (p["id"], s["id"])
    if env["WRAPBOOK_TEST_FILLED"]:
        pid, sid = env["WRAPBOOK_TEST_FILLED"].split("/")
        found["filled"] = (int(pid), int(sid))
    assert found["draft"], "No draft timecard on any current project (set WRAPBOOK_TEST_PROJECT/WRAPBOOK_TEST_TIMECARD)"
    assert found["filled"], "No filled timecard found (set WRAPBOOK_TEST_FILLED=<project>/<timecard>)"
    print(f"\n  draft={found['draft']} filled={found['filled']}")
    return found


@pytest.fixture(scope="module")
def draft_form(wb, targets):
    pid, sid = targets["draft"]
    return projects.timecard_form(wb, pid, sid)


def _draft_snapshot(wb, pid, sid):
    form = projects.timecard_form(wb, pid, sid)
    gross = next(s["gross"] for s in projects.project_details(wb, pid)["submissions"] if s["id"] == sid)
    times = {(s["date"], f): s.get(f) for s in form["shifts"] for f in parse.TIME_FIELDS}
    kits = len(projects.timecard(wb, pid, sid)["allowances"])
    return gross, times, kits


# ── reads ────────────────────────────────────────────────────────────────


class TestReads:
    def test_cdp_and_login(self, wb):
        assert backend.cdp_version()["Browser"].startswith(("Chrome", "HeadlessChrome"))
        assert wb.status()["logged_in"] is True

    def test_projects(self, wb):
        d = projects.list_projects(wb, include_past=True)
        assert len(d["current"]) >= 1
        for p in d["current"]:
            assert isinstance(p["id"], int) and p["name"] and p["company"] and p["rate"]
        assert all(isinstance(p["id"], int) for p in d["past"])

    def test_dashboard(self, wb, targets):
        subs = projects.project_details(wb, targets["filled"][0])["submissions"]
        assert subs
        for s in subs:
            assert isinstance(s["id"], int) and s["status"] and isinstance(s["gross"], float)

    def test_filled_timecard_gross_matches(self, wb, targets):
        t = projects.timecard(wb, *targets["filled"])
        assert t["days"], "filled timecard has no days"
        for d in t["days"]:
            assert d["times"].get("Start") and d["times"].get("End")
        total = sum(d["gross"] or 0 for d in t["days"])
        assert t["gross"] is not None
        # Wrapbook's "Gross wages" = day wages + allowances (day gross values plus each allowance total).
        allowances = sum(a["total"] or 0 for a in t["allowances"])
        assert abs(total + allowances - t["gross"]) < 0.02, (total, allowances, t["gross"])

    def test_draft_form_shape(self, draft_form):
        assert draft_form["editable"]
        dates = [s["date"] for s in draft_form["shifts"]]
        assert len(dates) == 7 and dates == sorted(dates)
        for s in draft_form["shifts"]:
            for f in parse.TIME_FIELDS:
                assert f in s
        assert any(t["kind"] == "kit-rentals" for t in draft_form["allowance_types"])
        assert draft_form["week_start"] == dates[0] or draft_form["week_start"] <= dates[0]

    def test_open_weeks(self, wb, targets):
        weeks = projects.open_weeks(wb, targets["draft"][0])
        for w in weeks:
            assert len(w["start_date"]) == 10 and w["start_date"][4] == "-"

    def test_payments_and_paystub(self, wb, tmp_path):
        pays = status.payments(wb, max_pages=1)
        assert pays and pays[0]["net_pay"] is not None and pays[0]["id"]
        out = tmp_path / f"paystub-{pays[0]['id']}.pdf"
        res = status.download_paystub(wb, pays[0]["id"], str(out))
        data = out.read_bytes()
        assert data.startswith(b"%PDF-") and len(data) > 1024
        print(f"\n  PDF: {res['path']} ({res['bytes']:,} bytes)")

    def test_export_week(self, wb, targets):
        t = projects.timecard(wb, *targets["filled"])
        rows = list(csv.DictReader(io.StringIO(status.export_week(t, "csv"))))
        assert list(rows[0].keys()) == status.EXPORT_COLUMNS
        assert len(rows) == len(t["days"]) + len(t["allowances"])
        j = json.loads(status.export_week(t, "json"))
        assert len(j["days"]) == len(t["days"])

    def test_kit_rental_detail(self, wb):
        for p in projects.list_projects(wb)["current"]:
            for s in projects.project_details(wb, p["id"])["submissions"]:
                if not s["allowances"]:
                    continue
                t = projects.timecard(wb, p["id"], s["id"])
                for a in t["allowances"]:
                    if a["href"] and "kit-rentals" in a["href"]:
                        k = projects.kit_rental(wb, p["id"], int(a["href"].split("/")[-1]))
                        assert k["total"] == a["total"] and k["date"]
                        return
        pytest.fail("no kit/box fee found on current projects")


# ── writes: dry runs on the real form ────────────────────────────────────


class TestDryRunWrites:
    def test_fill_two_days_dry_run(self, wb, targets, draft_form):
        pid, sid = targets["draft"]
        before = _draft_snapshot(wb, pid, sid)
        d1, d2 = draft_form["shifts"][4]["date"], draft_form["shifts"][5]["date"]
        days = [tc.build_day(d1, "8:00", "19:00", ["13:00-14:00"]), tc.build_day(d2, "7am", "7:30pm", ["1pm-1:30pm"])]
        res = wb.fill_timecard(pid, sid, [{"date": d["date"], "fields": d["fields"]} for d in days], apply=False)
        fd = dict(res["form_data"])
        idx = {s["date"]: s["index"] for s in draft_form["shifts"]}
        p = "payables_submission[shifts_attributes]"
        assert fd[f"{p}[{idx[d1]}][_dirty]"] == "1" and fd[f"{p}[{idx[d2]}][_dirty]"] == "1"
        assert fd[f"{p}[{idx[d1]}][detail_attributes][localized_start_at]"] == "8:00AM"
        assert fd[f"{p}[{idx[d2]}][detail_attributes][localized_end_at]"] == "7:30PM"
        assert fd[f"{p}[{idx[d2]}][detail_attributes][localized_meal_1_start_at]"] == "1:00PM"
        touched = {k.split("]")[1].lstrip("[") for k in fd if k.startswith(p)}
        assert touched == {str(idx[d1]), str(idx[d2])}
        assert res["applied"] is False
        assert _draft_snapshot(wb, pid, sid) == before, "dry run changed the draft!"

    def test_fill_rejects_date_outside_week(self, wb, targets):
        with pytest.raises(backend.WrapbookError, match="not on this timecard"):
            wb.fill_timecard(*targets["draft"], [{"date": "1999-01-01", "fields": {"localized_start_at": "8:00AM"}}])

    def test_crewcall_workflow_dry_run(self, wb, targets, draft_form):
        """Crew Call week remapped onto the draft's dates, filled into the real form, not saved."""
        pid, sid = targets["draft"]
        before = _draft_snapshot(wb, pid, sid)
        sample = os.path.join(os.path.dirname(__file__), "fixtures", "crewcall_report.csv")
        with open(sample, encoding="utf-8-sig") as f:
            report = parse_crewcall_report(f.read())
        for d, shift in zip(report["days"], draft_form["shifts"][1:]):
            d["date"] = shift["date"]
        days, _ = crewcall_to_days(report)
        res = wb.fill_timecard(pid, sid, [{"date": d["date"], "fields": d["fields"]} for d in days])
        fd = dict(res["form_data"])
        for d in days:
            i = next(s["index"] for s in draft_form["shifts"] if s["date"] == d["date"])
            assert fd[f"payables_submission[shifts_attributes][{i}][detail_attributes][localized_start_at]"] == \
                d["fields"]["localized_start_at"]
        assert _draft_snapshot(wb, pid, sid) == before

    def test_kit_dry_run_with_attachment(self, wb, targets, draft_form, tmp_path):
        pid, sid = targets["draft"]
        before = _draft_snapshot(wb, pid, sid)
        inv = tmp_path / "inventory.csv"
        inv.write_text("item,daily\nMonitor,250\n")
        date = draft_form["shifts"][5]["date"]
        res = wb.add_kit_rental(pid, sid, draft_form["week_start"], date, 2, 250, "Monitor kit", [str(inv)])
        fd = res["form_data"]
        d = {k: v for k, v in fd if not k.endswith("[append_files][]")}
        assert d["payable_kit_rental[date]"] == date and res["date_value"] == date
        assert d["payable_kit_rental[units]"] == "2" and float(d["payable_kit_rental[unit_amount]"]) == 250
        assert d["payable_kit_rental[notes]"] == "Monitor kit"
        assert any(k == "payable_kit_rental[append_files][]" and "inventory.csv" in v for k, v in fd)
        assert _draft_snapshot(wb, pid, sid) == before

    def test_submit_discovery_clicks_nothing(self, wb, targets):
        res = wb.discover_submit(*targets["draft"], confirm=False)
        assert res["submitted"] is False
        assert isinstance(res["submit_buttons"], list)


# ── installed CLI ────────────────────────────────────────────────────────


class TestCLISubprocess:
    CLI_BASE = _resolve_cli("wrapbook-cli")

    def _run(self, args, home, check=True):
        env = dict(os.environ, WRAPBOOK_CLI_HOME=str(home))
        env.pop("WRAPBOOK_CLI_SESSION", None)
        env.pop("WRAPBOOK_ALLOW_UNVERIFIED", None)
        return subprocess.run(self.CLI_BASE + args, capture_output=True, text=True, check=check, env=env)

    def test_help_and_version(self, tmp_path):
        assert "timecard" in self._run(["--help"], tmp_path).stdout
        from wrapbook_cli import __version__
        assert __version__ in self._run(["--version"], tmp_path).stdout

    def test_project_list_json(self, tmp_path):
        data = json.loads(self._run(["--json", "project", "list"], tmp_path).stdout)
        assert data["current"] and isinstance(data["current"][0]["id"], int)

    def test_timecard_show_json(self, tmp_path, targets):
        pid, sid = targets["filled"]
        data = json.loads(self._run(["--json", "timecard", "show", str(sid), "--project", str(pid)], tmp_path).stdout)
        assert data["submission_id"] == sid and data["days"]

    def test_full_dry_run_flow(self, tmp_path, targets, draft_form):
        pid, sid = targets["draft"]
        date = draft_form["shifts"][5]["date"]
        self._run(["project", "use", str(pid)], tmp_path)
        self._run(["timecard", "use", str(sid)], tmp_path)
        self._run(["timecard", "set-day", date, "--start", "7am", "--end", "7pm", "--meal", "1pm-1:30pm"], tmp_path)
        data = json.loads(self._run(["--json", "timecard", "save"], tmp_path).stdout)
        assert data["applied"] is False and data["dates"] == [date]
        assert any(v == "7:00PM" for k, v in data["form_data"] if k.endswith("[localized_end_at]"))
        staged = json.loads(self._run(["--json", "timecard", "staged"], tmp_path).stdout)
        assert [d["date"] for d in staged["staged"]] == [date], "dry run must keep the staged edit"

    def test_apply_is_gated(self, tmp_path, targets):
        pid, sid = targets["draft"]
        self._run(["timecard", "set-day", "2026-11-20", "--start", "7", "--end", "19"], tmp_path)
        r = self._run(["timecard", "save", "--apply", "--project", str(pid), str(sid)], tmp_path, check=False)
        assert r.returncode == 2 and "not been verified" in r.stderr


# ── tax documents / onboarding (read-only) ───────────────────────────────


class TestTaxAndOnboarding:
    def test_tax_list(self, wb):
        from wrapbook_cli.core import documents
        d = documents.tax_documents(wb)
        assert any(w["form"] == "W-4" for w in d["withholding"])
        assert d["year_end"] and all(isinstance(y["year"], int) and y["id"] for y in d["year_end"])

    def test_tax_download_latest_year(self, wb, tmp_path):
        from wrapbook_cli.core import documents
        latest = max(y["year"] for y in documents.tax_documents(wb)["year_end"])
        saved = documents.download_tax_documents(wb, str(tmp_path), year=latest)
        assert saved and all(s["type"] == "year-end" and s["year"] == latest for s in saved)
        for s in saved:
            data = open(s["path"], "rb").read()
            assert data.startswith(b"%PDF-") and len(data) > 1024
            print(f"\n  PDF: {s['path']} ({s['bytes']:,} bytes)")

    def test_withholding_download(self, wb, tmp_path):
        from wrapbook_cli.core import documents
        saved = documents.download_tax_documents(wb, str(tmp_path), kind="withholding")
        assert {s["form"] for s in saved} >= {"W-4"}
        assert all(open(s["path"], "rb").read(5) == b"%PDF-" for s in saved)

    def test_onboarding_status(self, wb, targets):
        from wrapbook_cli.core import documents
        d = documents.onboarding_status(wb, targets["draft"][0])
        assert "Payment Method" in d["account"]
        p = d["projects"][0]
        assert p["project_id"] == targets["draft"][0] and p["onboarding"] and isinstance(p["pending_signatures"], list)

    def test_project_docs_download(self, wb, targets, tmp_path):
        from wrapbook_cli.core import documents
        saved = documents.download_project_documents(wb, targets["draft"][0], str(tmp_path))
        assert saved and all(open(s["path"], "rb").read(5) == b"%PDF-" for s in saved)

    def test_cli_tax_list_json(self, tmp_path):
        r = TestCLISubprocess()._run(["--json", "tax", "list"], tmp_path)
        assert json.loads(r.stdout)["year_end"]

    def test_cli_onboarding_json(self, tmp_path, targets):
        r = TestCLISubprocess()._run(["--json", "onboarding", "status", "--project", str(targets["draft"][0])], tmp_path)
        assert json.loads(r.stdout)["projects"][0]["onboarding"]
