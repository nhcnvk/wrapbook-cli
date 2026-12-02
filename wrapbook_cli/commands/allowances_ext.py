"""Plugin: allowances and expenses beyond kit/box fees.

Adds `allowance add|list|show|form` to the existing `allowance` group and
`import crewcall-mileage` to the `import` group.
"""

from __future__ import annotations

import csv
import io
import re

import click

from wrapbook_cli.core import allowances_ext as ax
from wrapbook_cli.core import projects
from wrapbook_cli.core.importers import parse_crewcall_report

KIND_HELP = ", ".join(ax.KINDS)


def _draft_context(wb, pid, sid, kind=None):
    """Week start of a draft timecard, checking the kind is enabled on it."""
    from wrapbook_cli.utils.wrapbook_backend import WrapbookError

    form = projects.timecard_form(wb, pid, sid)
    if not form["editable"] or not form.get("week_start"):
        raise WrapbookError("Timecard is not an editable draft; allowances can only be added to drafts")
    if kind:
        spec = ax.KINDS[kind]
        enabled = set()
        for t in form["allowance_types"]:
            try:
                enabled.add(ax.kind_from_route(t["kind"], _q(t["url"])))
            except ax.AllowanceError:
                pass
        if kind not in enabled:
            raise WrapbookError(f"{spec['label']} is not enabled on this project. Enabled: {', '.join(sorted(enabled))}")
    return form["week_start"]


def _q(url):
    from urllib.parse import parse_qs, urlparse

    return {k: v[0] for k, v in parse_qs(urlparse(url).query).items()}


def crewcall_mileage(text: str) -> list[dict]:
    """Crew Call report -> [{date, label, miles, rate_per_mile, legs}] for days with chargeable mileage."""
    report = parse_crewcall_report(text)
    rows = list(csv.reader(io.StringIO(text)))
    blocks, current = [], None
    for i, r in enumerate(rows):
        if r and re.match(r"^[A-Z][A-Z ]*DAY \d+$", r[0].strip()) and "CALL" in r:
            current = {"rate": None, "legs": []}
            blocks.append(current)
        elif current is not None and r[:1] == ["CHARGEABLE MILEAGE"]:
            try:
                current["rate"] = float(r[3])
            except (IndexError, ValueError):
                pass
            j = i + 2
            while j < len(rows) and rows[j] and rows[j][0] != "TOTAL:":
                if len(rows[j]) >= 3:
                    current["legs"].append({"from": rows[j][0], "to": rows[j][1], "miles": rows[j][2]})
                j += 1
    out = []
    for d, b in zip(report["days"], blocks):
        if d["mileage_miles"]:
            out.append({"date": d["date"], "label": d["label"], "miles": d["mileage_miles"],
                        "rate_per_mile": b["rate"], "legs": b["legs"]})
    return out


def register(cli):
    from wrapbook_cli.cli import (
        dry_run, emit, get_session, handle_error, money, project_arg, require_writes, table, timecard_arg,
        with_wrapbook,
    )

    allowance = cli.commands["allowance"]
    import_grp = cli.commands["import"]

    @allowance.command("add")
    @click.option("--kind", required=True, help=f"Allowance kind: {KIND_HELP}")
    @click.option("--date", "date_", required=True, help="Date of expense, YYYY-MM-DD (inside the timecard's week)")
    @click.option("--amount", type=float, default=None, help="Amount per unit (the whole amount for 'expense')")
    @click.option("--units", "--days", "units", type=float, default=None, help="Units, usually days (default 1)")
    @click.option("--rate", type=float, default=None, help="Alias of --amount (per-unit rate)")
    @click.option("--miles", type=float, default=None, help="Mileage: number of miles (Wrapbook applies its rate)")
    @click.option("--notes", "--description", "notes", default=None, help="Notes for the production")
    @click.option("--location", default=None, help="Work location id or text (default: Wrapbook's preselected one)")
    @click.option("--file", "files", multiple=True, type=click.Path(exists=True, dir_okay=False),
                  help="Receipt / mileage log / attachment (repeatable)")
    @click.option("--apply", is_flag=True, help="Save the allowance in Wrapbook")
    @click.option("--project", "project_id", type=int)
    @click.option("--timecard", "submission_id", type=int)
    def allowance_add(kind, date_, amount, units, rate, miles, notes, location, files, apply, project_id,
                      submission_id):
        """Add an allowance or expense to a draft timecard. Dry run unless --apply."""
        sess = get_session()
        pid, sid = project_arg(project_id), timecard_arg(submission_id)
        if rate is not None and amount is not None and rate != amount:
            return handle_error(ax.AllowanceError("give --amount or --rate, not both"))
        try:
            k = ax.resolve_kind(kind)
            week = sess.data.get("week_start") if sess.data.get("submission_id") == sid else None
            v = ax.build_allowance(k, date_, units=units, amount=amount if amount is not None else rate,
                                   miles=miles, notes=notes, files=list(files), location=location, week_start=week)
        except (ax.AllowanceError, OSError) as e:
            return handle_error(e)
        apply = apply and not dry_run()
        if apply:
            require_writes(f"Adding a {ax.KINDS[k]['label'].lower()}")

        def run(wb):
            week_start = _draft_context(wb, pid, sid, k)
            if not 0 <= (_d(date_) - _d(week_start)).days <= 6:
                raise ax.AllowanceError(f"{date_} is outside this timecard's week (starts {week_start})")
            return ax.fill_allowance(wb, pid, sid, week_start, k, v, apply=apply)
        res = with_wrapbook(run)
        if res is None:
            return
        res["allowance"] = v

        def human(r):
            what = (f"{v['miles']:g} miles (Wrapbook total {money(r.get('mileage_amount'))})" if v["miles"] else
                    f"{v['units']:g} × {money(v['unit_amount'])} = {money(v['total'])}")
            att = f" with {len(v['files'])} attachment(s)" if v["files"] else ""
            if r["applied"]:
                click.echo(f"Saved {v['label']} {what} on {v['date']}.")
            else:
                click.echo(f"Dry run: {v['label']} {what} on {v['date']}{att}. Add --apply to save.")
            for w in v["warnings"]:
                click.echo(f"- {w}")
        emit(res, human)

    @allowance.command("list")
    @click.option("--project", "project_id", type=int)
    @click.argument("submission_id", type=int, required=False)
    def allowance_list(project_id, submission_id):
        """All allowances/expenses on a timecard, with details from each one's view."""
        pid, sid = project_arg(project_id), timecard_arg(submission_id)
        data = with_wrapbook(lambda wb: ax.list_on_timecard(wb, pid, sid))
        if data is None:
            return

        def human(d):
            if not d:
                click.echo("No allowances on this timecard.")
                return
            table(["ID", "Date", "Type", "Units", "Amount", "Total", "Status", "Payment", "Notes"],
                  [[a.get("allowance_id"), a.get("date") or a["row"].get("date"), a.get("type"),
                    a.get("miles") and f"{a['miles']:g} mi" or a["row"].get("units"), money(a.get("amount")),
                    money(a.get("total")), a.get("status") or a["row"].get("status"), a.get("payment"),
                    (a.get("notes") or a.get("items") or "")[:40]] for a in d])
        emit(data, human)

    @allowance.command("show")
    @click.argument("kind")
    @click.argument("allowance_id", type=int)
    @click.option("--project", "project_id", type=int)
    def allowance_show(kind, allowance_id, project_id):
        """One allowance/expense as Wrapbook shows it (KIND e.g. mileage, expense, per-diem)."""
        pid = project_arg(project_id)
        try:
            k = ax.resolve_kind(kind)
        except ax.AllowanceError as e:
            return handle_error(e)
        data = with_wrapbook(lambda wb: ax.show(wb, pid, k, allowance_id))
        if data is None:
            return

        def human(d):
            click.echo(f"{d['type']} #{d['allowance_id']}  {d.get('date')}  total {money(d['total'])}")
            for label, value in d["fields"].items():
                click.echo(f"  {label}: {value}")
            if d.get("edit_url"):
                click.echo(f"  (editable: {d['edit_url']})")
        emit(data, human)

    @allowance.command("form")
    @click.option("--kind", required=True, help=f"Allowance kind: {KIND_HELP}")
    @click.option("--date", "date_", default=None, help="Date (default: last day of the week)")
    @click.option("--project", "project_id", type=int)
    @click.option("--timecard", "submission_id", type=int)
    def allowance_form(kind, date_, project_id, submission_id):
        """Show the fields Wrapbook's new-allowance form asks for (read only)."""
        pid, sid = project_arg(project_id), timecard_arg(submission_id)
        try:
            k = ax.resolve_kind(kind)
        except ax.AllowanceError as e:
            return handle_error(e)

        def run(wb):
            week_start = _draft_context(wb, pid, sid, k)
            from datetime import timedelta
            d = date_ or (_d(week_start) + timedelta(days=6)).isoformat()
            return ax.new_form(wb, pid, sid, week_start, k, d)
        data = with_wrapbook(run)
        if data is None:
            return

        def human(d):
            click.echo(f"{d['title']}  ->  {d['method']} {d['action']}   (dates {d['date_min']}..{d['date_max']})")
            if d["banner"]:
                click.echo(f"  {d['banner']}")
            table(["Field", "Label", "Req", "Value"],
                  [[f["key"], f["label"] or f"({f['type']})", "yes" if f["required"] else "",
                    "(computed)" if f["disabled"] else f["value"]] for f in d["fields"]])
            if d["attachments"]:
                a = d["attachments"]
                click.echo(f"  Attachments: {a['label']}{' (required)' if a['required'] else ''}")
        emit(data, human)

    @import_grp.command("crewcall-mileage")
    @click.argument("report_csv", type=click.Path(exists=True, dir_okay=False))
    @click.option("--check", is_flag=True, help="Dry-run each in-week day through Wrapbook's mileage form")
    @click.option("--file", "files", multiple=True, type=click.Path(exists=True, dir_okay=False),
                  help="Mileage log to attach in the dry run (repeatable)")
    @click.option("--project", "project_id", type=int)
    @click.option("--timecard", "submission_id", type=int)
    def import_crewcall_mileage(report_csv, check, files, project_id, submission_id):
        """Turn Crew Call CHARGEABLE MILEAGE into mileage allowances (preview / dry runs only)."""
        try:
            with open(report_csv, encoding="utf-8-sig") as f:
                days = crewcall_mileage(f.read())
            entries = [dict(ax.build_allowance("mileage", d["date"], miles=d["miles"], files=list(files),
                                               allow_missing_files=True), source=d) for d in days]
        except (ValueError, OSError) as e:
            return handle_error(e)
        data = {"entries": entries, "checked": [], "skipped": []}
        if check:
            pid, sid = project_arg(project_id), timecard_arg(submission_id)

            def run(wb):
                week_start = _draft_context(wb, pid, sid, "mileage")
                for e in entries:
                    if 0 <= (_d(e["date"]) - _d(week_start)).days <= 6:
                        r = ax.fill_allowance(wb, pid, sid, week_start, "mileage", e)
                        data["checked"].append({"date": e["date"], "miles": e["miles"],
                                                "wrapbook_total": r.get("mileage_amount"),
                                                "wrapbook_rate": r.get("mileage_rate"),
                                                "form_data": r["form_data"]})
                    else:
                        data["skipped"].append({"date": e["date"], "reason": f"outside week starting {week_start}"})
                data["week_start"] = week_start
                return data
            if with_wrapbook(run) is None:
                return

        def human(r):
            if not r["entries"]:
                click.echo("No chargeable mileage in this report.")
            table(["Date", "Day", "Miles", "Crew Call rate", "Crew Call amount"],
                  [[e["date"], e["source"]["label"], f"{e['miles']:g}", e["source"]["rate_per_mile"],
                    money(round(e["miles"] * e["source"]["rate_per_mile"], 2)) if e["source"]["rate_per_mile"]
                    else "-"] for e in r["entries"]])
            for c in r["checked"]:
                click.echo(f"Dry run {c['date']}: Wrapbook would pay {money(c['wrapbook_total'])} "
                           f"at ${c['wrapbook_rate']}/mile.")
            for s in r["skipped"]:
                click.echo(f"Skipped {s['date']}: {s['reason']}.")
            if any(e["warnings"] for e in r["entries"]):
                click.echo("- Wrapbook requires a mileage log; pass --file when adding.")
            click.echo("Add each with `allowance add --kind mileage --date D --miles M --file LOG --apply`.")
        emit(data, human)


def _d(s):
    from datetime import date

    return date.fromisoformat(s)
