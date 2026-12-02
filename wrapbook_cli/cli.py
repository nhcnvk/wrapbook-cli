"""wrapbook-cli: worker-side CLI for Wrapbook timecards, kit/box fees and payments.

Reads come from the live Wrapbook app through a dedicated, logged-in Chrome.
Writes are dry runs unless --apply is given, and the timecard submit step also
needs --confirm. Until the write path has been checked on a real week, writes
are blocked unless `config set writes_verified true` (or
WRAPBOOK_ALLOW_UNVERIFIED=1) is set.
"""

from __future__ import annotations

import json
import os
import shlex
import sys

import click

from wrapbook_cli import __version__
from wrapbook_cli.core import allowances as kit_mod
from wrapbook_cli.core import documents, importers, projects, status
from wrapbook_cli.core import timecard as tc_mod
from wrapbook_cli.core.session import Session
from wrapbook_cli.utils import wrapbook_backend as backend

_repl_mode = False
_session: Session | None = None


def get_session() -> Session:
    global _session
    if _session is None:
        _session = Session(os.environ.get("WRAPBOOK_CLI_SESSION"))
    return _session


# ── output helpers ───────────────────────────────────────────────────────


def _ctx_obj():
    ctx = click.get_current_context()
    return ctx.find_root().obj or {}


def emit(data, human=None):
    if _ctx_obj().get("json"):
        click.echo(json.dumps(data, indent=2, default=str))
    elif human:
        human(data)
    else:
        click.echo(json.dumps(data, indent=2, default=str))


def table(headers, rows):
    rows = [["" if c is None else str(c) for c in r] for r in rows]
    widths = [max(len(h), *(len(r[i]) for r in rows)) if rows else len(h) for i, h in enumerate(headers)]
    click.echo("  ".join(h.ljust(w) for h, w in zip(headers, widths)))
    click.echo("  ".join("-" * w for w in widths))
    for r in rows:
        click.echo("  ".join(c.ljust(w) for c, w in zip(r, widths)))


def money(v):
    return "-" if v is None else f"${v:,.2f}"


def handle_error(e: Exception):
    if _ctx_obj().get("json"):
        click.echo(json.dumps({"error": type(e).__name__, "message": str(e)}), err=False)
    else:
        click.echo(f"Error: {e}", err=True)
    if not _repl_mode:
        sys.exit(1)


def with_wrapbook(fn):
    """Run fn(wb) with a live CDP connection, turning backend errors into clean exits."""
    try:
        with backend.Wrapbook() as wb:
            return fn(wb)
    except (backend.WrapbookError, tc_mod.TimeError, kit_mod.KitError) as e:
        handle_error(e)
    except Exception as e:  # Playwright errors (tab closed, timeout, CDP gone) -> clean message
        if type(e).__module__.startswith("playwright"):
            handle_error(backend.WrapbookError(f"Browser error ({type(e).__name__}): {str(e).splitlines()[0]}. "
                                               "Check `browser status`, then retry."))
        else:
            raise


def dry_run() -> bool:
    return bool(_ctx_obj().get("dry_run"))


def require_writes(what: str, submit: bool = False):
    """Refuse real writes until enabled. Saves need writes_verified; anything that sends something to
    the production (timecard submit, agent requests) also needs submit_verified."""
    sess = get_session()
    if os.environ.get("WRAPBOOK_ALLOW_UNVERIFIED") == "1":
        return
    if not sess.get_config("writes_verified"):
        raise click.UsageError(
            f"{what} would write to Wrapbook, but the write path has not been verified on a real week yet. "
            "Re-run without --apply to see the exact form data. Once one real save has been checked in "
            "Wrapbook, run `config set writes_verified true` (or set WRAPBOOK_ALLOW_UNVERIFIED=1 for one run)."
        )
    if submit and not sess.get_config("submit_verified"):
        raise click.UsageError(
            f"{what} sends it to the production, and that step hasn't been checked on a real timecard yet. "
            "Run it without --confirm/--apply to see what would be clicked, then "
            "`config set submit_verified true` once you're happy with it."
        )


def project_arg(project_id):
    return project_id or get_session().require("project_id")


def timecard_arg(submission_id):
    return submission_id or get_session().require("submission_id")


# ── root group ───────────────────────────────────────────────────────────


@click.group(invoke_without_command=True)
@click.option("--json", "use_json", is_flag=True, help="Machine-readable JSON output")
@click.option("--dry-run", "dry_run_", is_flag=True, default=False,
              help="Don't save local session state and never write to Wrapbook")
@click.version_option(__version__, prog_name="wrapbook-cli")
@click.pass_context
def cli(ctx, use_json, dry_run_):
    """Wrapbook worker CLI: timecards, kit/box fees, payments.

    Run with no command to start the interactive REPL.
    """
    ctx.ensure_object(dict)
    ctx.obj.update({"json": use_json, "dry_run": dry_run_})
    if ctx.invoked_subcommand is None:
        ctx.invoke(repl)


@cli.result_callback()
def auto_save_on_exit(result, use_json, dry_run_, **kwargs):
    if _repl_mode or dry_run_:
        return
    sess = get_session()
    if sess._modified:
        try:
            sess.save_session()
        except Exception as e:
            click.echo(f"Warning: auto-save failed: {e}", err=True)


# ── browser / auth ───────────────────────────────────────────────────────


@cli.group()
def browser():
    """Manage the dedicated Wrapbook Chrome (CDP on 127.0.0.1:9741)."""


@browser.command("start")
@click.option("--headless", is_flag=True, help="No window (only works while a login is still valid)")
@click.option("--display", default=None, help="X display for the window (default $DISPLAY or :10)")
def browser_start(headless, display):
    """Launch the dedicated Chrome profile used for Wrapbook."""
    try:
        res = backend.start_browser(headless=headless, display=display)
    except backend.WrapbookError as e:
        return handle_error(e)
    emit(res, lambda r: click.echo(
        f"Chrome {'already running' if r.get('already_running') else 'started'} ({r.get('browser')}) on {r['cdp']}"))


@browser.command("status")
def browser_status():
    """Show whether the dedicated Chrome is reachable."""
    info = backend.cdp_version()
    data = {"running": bool(info), "cdp": backend.CDP_URL, "browser": (info or {}).get("Browser"),
            "profile": str(backend.PROFILE_DIR)}
    emit(data, lambda d: click.echo(f"{'running' if d['running'] else 'NOT running'}  {d['cdp']}  {d['browser'] or ''}"))


@cli.group()
def auth():
    """Login state of the Wrapbook session."""


@auth.command("status")
def auth_status():
    """Check that the dedicated Chrome is logged in to Wrapbook."""
    res = with_wrapbook(lambda wb: wb.status())
    if res:
        emit(res, lambda r: click.echo("Logged in to Wrapbook."))


# ── projects ─────────────────────────────────────────────────────────────


@cli.group()
def project():
    """Projects you're hired on."""


@project.command("list")
@click.option("--past", is_flag=True, help="Include the past-projects table")
def project_list(past):
    """List current (and optionally past) projects."""
    data = with_wrapbook(lambda wb: projects.list_projects(wb, include_past=past))
    if data is None:
        return

    def human(d):
        table(["ID", "Project", "Company", "Job", "Dates", "Rate", "Kit"],
              [[p["id"], p["name"], p["company"], p["job_title"], p["dates"], p["rate"], p["kit_rate"]]
               for p in d["current"]])
        if d.get("past"):
            click.echo("\nPast projects")
            table(["ID", "Project", "Company", "Job"], [[p["id"], p["name"], p["company"], p["job_title"]] for p in d["past"]])
    emit(data, human)


@project.command("show")
@click.argument("project_id", type=int, required=False)
def project_show(project_id):
    """Timecards (submissions) on a project."""
    pid = project_arg(project_id)
    data = with_wrapbook(lambda wb: projects.project_details(wb, pid))
    if data is None:
        return
    emit(data, lambda d: table(
        ["Timecard", "Week ending", "Days", "Hours", "Allow.", "Gross", "Status", "Payments", "Editable"],
        [[s["id"], s["week_ending"], s["days"], s["hours"], s["allowances"], money(s["gross"]), s["status"],
          s["payments"], "yes" if s["editable"] else ""] for s in d["submissions"]]))


@project.command("use")
@click.argument("project_id", type=int)
def project_use(project_id):
    """Pin a project for the following commands."""
    def run(wb):
        data = projects.list_projects(wb, include_past=True)
        name = next((p["name"] for p in data["current"] + data.get("past", []) if p["id"] == project_id), None)
        if name is None:
            raise backend.WrapbookError(f"Project {project_id} is not in your project list")
        return name
    name = with_wrapbook(run)
    if name is None:
        return
    get_session().use_project(project_id, name)
    emit({"project_id": project_id, "project_name": name}, lambda d: click.echo(f"Using project {project_id}: {name}"))


# ── weeks ────────────────────────────────────────────────────────────────


@cli.group()
def week():
    """Workweeks you can open a new timecard for."""


@week.command("list")
@click.option("--project", "project_id", type=int)
def week_list(project_id):
    """List workweeks open for a new timecard."""
    pid = project_arg(project_id)
    data = with_wrapbook(lambda wb: projects.open_weeks(wb, pid))
    if data is None:
        return
    emit(data, lambda d: table(["Week start", "Week ending"], [[w["start_date"], w["week_ending"]] for w in d])
         if d else click.echo("No open workweeks. Ask the production coordinator to open the dates."))


@week.command("new")
@click.argument("start_date")
@click.option("--project", "project_id", type=int)
@click.option("--apply", is_flag=True, help="Actually create the timecard")
def week_new(start_date, project_id, apply):
    """Create a new draft timecard for the week starting START_DATE (YYYY-MM-DD)."""
    pid = project_arg(project_id)
    apply = apply and not dry_run()
    if apply:
        require_writes("Creating a timecard")
    data = with_wrapbook(lambda wb: wb.create_timecard(pid, start_date, apply=apply))
    if data:
        emit(data, lambda d: click.echo(
            f"Created draft timecard: {d.get('after_url')}" if d["applied"]
            else f"Dry run: would open a timecard for week starting {start_date}. Add --apply to create it."))


# ── timecards ────────────────────────────────────────────────────────────


@cli.group()
def timecard():
    """Show, fill and submit weekly timecards."""


@timecard.command("use")
@click.argument("submission_id", type=int)
@click.option("--project", "project_id", type=int)
def timecard_use(submission_id, project_id):
    """Pin a timecard (submission) for set-day/save/kit commands."""
    pid = project_arg(project_id)
    def run(wb):
        d = projects.project_details(wb, pid)
        row = next((s for s in d["submissions"] if s["id"] == submission_id), None)
        if row is None:
            raise backend.WrapbookError(f"Timecard {submission_id} is not on project {pid}")
        form = projects.timecard_form(wb, pid, submission_id) if row["editable"] else {}
        return row, form.get("week_start")
    res = with_wrapbook(run)
    if res is None:
        return
    row, week_start = res
    sess = get_session()
    if sess.data.get("project_id") != pid:
        sess.use_project(pid)
    sess.use_timecard(submission_id, row["week_ending"], week_start)
    emit({"submission_id": submission_id, "week_ending": row["week_ending"], "status": row["status"],
          "editable": row["editable"], "week_start": week_start},
         lambda d: click.echo(f"Using timecard {submission_id} (week ending {d['week_ending']}, {d['status']})"
                              + ("" if d["editable"] else ". Read-only: it's no longer a draft.")))


@timecard.command("show")
@click.argument("submission_id", type=int, required=False)
@click.option("--project", "project_id", type=int)
def timecard_show(submission_id, project_id):
    """Days, hours, wages and allowances exactly as Wrapbook computed them."""
    pid, sid = project_arg(project_id), timecard_arg(submission_id)
    data = with_wrapbook(lambda wb: projects.timecard(wb, pid, sid))
    if data is None:
        return

    def human(d):
        click.echo(f"Week ending {d['week_ending']}  ·  {d['status']}  ·  gross {money(d['gross'])}  ·  payments {d['payment']}")
        for n in d["notices"]:
            click.echo(f"! {n}")
        if d["days"]:
            table(["Day", "Start", "Meal 1", "Meal 2", "End", "Worked", "Recognized", "Gross"],
                  [[x["day"], x["times"].get("Start"), "-".join(x["times"]["Meal 1"]) if x["times"].get("Meal 1") else "",
                    "-".join(x["times"]["Meal 2"]) if x["times"].get("Meal 2") else "", x["times"].get("End"),
                    x["items"].get("Time Worked"), x["items"].get("Time Recognized"), money(x["gross"])] for x in d["days"]])
        else:
            click.echo("No days entered.")
        if d["allowances"]:
            click.echo("\nAllowances & expenses")
            table(["Date", "Type", "Units", "Status", "Payment", "Total"],
                  [[a["date"], a["type"], a["units"], a["status"], a["payment"], money(a["total"])] for a in d["allowances"]])
    emit(data, human)


@timecard.command("set-day")
@click.argument("date")
@click.option("--start", required=True, help="Call/start time, e.g. 07:00, 7am, 7.5")
@click.option("--end", required=True, help="Wrap/end time, e.g. 19:30, 7:30pm")
@click.option("--meal", "meals", multiple=True, help="Meal break range, e.g. 13:00-13:30 (repeat for meal 2)")
def timecard_set_day(date, start, end, meals):
    """Stage one day's times (DATE = YYYY-MM-DD). Nothing is sent until `timecard save --apply`."""
    try:
        day = tc_mod.build_day(date, start, end, list(meals))
    except tc_mod.TimeError as e:
        return handle_error(e)
    get_session().stage(day)
    emit(day, lambda d: (click.echo(f"Staged {date}: {d['summary']['start']}-{d['summary']['end']}"
                                    f"{' meals ' + ', '.join(d['summary']['meals']) if d['summary']['meals'] else ''}"
                                    f" ({d['summary']['hours_on_clock']} h on the clock)"),
                         [click.echo(f"! {w}") for w in d["warnings"]]))


@timecard.command("clear-day")
@click.argument("date")
def timecard_clear_day(date):
    """Stage clearing all times on DATE."""
    try:
        day = tc_mod.build_day(date, clear=True)
    except tc_mod.TimeError as e:
        return handle_error(e)
    get_session().stage(day)
    emit(day, lambda d: click.echo(f"Staged clearing {date}"))


@timecard.command("copy-day")
@click.argument("from_date")
@click.argument("to_date")
def timecard_copy_day(from_date, to_date):
    """Stage TO_DATE with the same times as the staged FROM_DATE."""
    sess = get_session()
    src = sess.data.get("staged", {}).get(from_date)
    if not src:
        return handle_error(click.UsageError(f"{from_date} is not staged; set it with set-day first"))
    day = tc_mod.copy_day(src, to_date)
    sess.stage(day)
    emit(day, lambda d: click.echo(f"Staged {to_date} as a copy of {from_date}"))


@timecard.command("staged")
def timecard_staged():
    """Show staged (unsaved) day edits."""
    sess = get_session()
    data = {"submission_id": sess.data.get("submission_id"), "week_ending": sess.data.get("week_ending"),
            "staged": sess.staged}
    emit(data, lambda d: table(["Date", "Start", "End", "Meals", "Clock h"],
                               [[x["date"], x["summary"].get("start", "clear"), x["summary"].get("end", ""),
                                 ", ".join(x["summary"].get("meals", [])), x["summary"].get("hours_on_clock", "")]
                                for x in d["staged"]]) if d["staged"] else click.echo("Nothing staged."))


@timecard.command("unstage")
@click.argument("date", required=False)
def timecard_unstage(date):
    """Drop one staged day, or all staged days."""
    get_session().unstage(date)
    emit({"unstaged": date or "all"}, lambda d: click.echo(f"Unstaged {d['unstaged']}"))


@timecard.command("save")
@click.option("--apply", is_flag=True, help="Click Save in Wrapbook (draft only, never submits)")
@click.option("--project", "project_id", type=int)
@click.argument("submission_id", type=int, required=False)
def timecard_save(apply, project_id, submission_id):
    """Fill the staged days into the Wrapbook draft. Without --apply, show the exact form data only."""
    sess = get_session()
    pid, sid = project_arg(project_id), timecard_arg(submission_id)
    days = sess.staged
    if not days:
        return handle_error(click.UsageError("Nothing staged. Use `timecard set-day` or `import crewcall --stage`."))
    apply = apply and not dry_run()
    if apply:
        require_writes("Saving the timecard")
    payload = [{"date": d["date"], "fields": d["fields"]} for d in days]
    res = with_wrapbook(lambda wb: wb.fill_timecard(pid, sid, payload, apply=apply))
    if res is None:
        return
    if res["applied"]:
        after = with_wrapbook(lambda wb: projects.timecard(wb, pid, sid))
        res["timecard_after"] = after
        sess.unstage()

    def human(r):
        if r["applied"]:
            a = r["timecard_after"]
            click.echo(f"Saved draft. Wrapbook now shows gross {money(a['gross'])} ({a['status']}).")
            for f in r.get("flash") or []:
                click.echo(f"  {f}")
        else:
            click.echo(f"Dry run: PATCH {r['form_action']} would send:")
            for k, v in r["form_data"]:
                if "detail_attributes" in k or k.endswith("[date]") or k.endswith("[_dirty]"):
                    click.echo(f"  {k} = {v!r}")
            click.echo("Add --apply to save the draft in Wrapbook.")
    emit(res, human)


@timecard.command("submit")
@click.option("--confirm", is_flag=True, help="Tick the attestation and submit for approval")
@click.option("--project", "project_id", type=int)
@click.argument("submission_id", type=int, required=False)
def timecard_submit(confirm, project_id, submission_id):
    """Submit a saved draft for approval. Without --confirm, only shows what would be clicked."""
    pid, sid = project_arg(project_id), timecard_arg(submission_id)
    confirm = confirm and not dry_run()
    if confirm:
        require_writes("Submitting the timecard", submit=True)
    res = with_wrapbook(lambda wb: wb.discover_submit(pid, sid, confirm=confirm))
    if res is None:
        return

    def human(r):
        if r["submitted"]:
            click.echo(f"Submitted. Now at {r.get('after_url')}")
            return
        if not r["submit_buttons"]:
            click.echo("No Submit control on this timecard. It needs saved entries and must still be a draft.")
            return
        click.echo("Would click: " + ", ".join(b["text"] for b in r["submit_buttons"]))
        for t in r["attestation_text"]:
            click.echo(f"Would tick: {t}")
        click.echo("Re-run with --confirm to submit.")
    emit(res, human)


# ── kit / allowances ─────────────────────────────────────────────────────


@cli.group()
def kit():
    """Kit/box fees (kit rentals)."""


@kit.command("add")
@click.option("--date", "date_", required=True, help="Date of expense, YYYY-MM-DD")
@click.option("--daily", type=float, required=True, help="Amount per unit (per day)")
@click.option("--units", type=float, default=1, show_default=True, help="Units (days)")
@click.option("--items", default=None, help="Kit list text for 'List kit items'")
@click.option("--items-file", type=click.Path(exists=True, dir_okay=False), help="Read the kit list from a file")
@click.option("--file", "files", multiple=True, type=click.Path(exists=True, dir_okay=False),
              help="Attach an inventory sheet or quote (repeatable)")
@click.option("--apply", is_flag=True, help="Save the kit fee in Wrapbook")
@click.option("--project", "project_id", type=int)
@click.option("--timecard", "submission_id", type=int)
def kit_add(date_, daily, units, items, items_file, files, apply, project_id, submission_id):
    """Add a kit/box fee to the pinned timecard. Dry run unless --apply."""
    sess = get_session()
    pid, sid = project_arg(project_id), timecard_arg(submission_id)
    try:
        k = kit_mod.build_kit(date_, daily, units, items, items_file, list(files))
    except (kit_mod.KitError, OSError) as e:
        return handle_error(e)
    apply = apply and not dry_run()
    if apply:
        require_writes("Adding a kit/box fee")

    def run(wb):
        week_start = sess.data.get("week_start") if sess.data.get("submission_id") == sid else None
        if not week_start:
            week_start = projects.timecard_form(wb, pid, sid).get("week_start")
        if not week_start:
            raise backend.WrapbookError("Timecard is not an editable draft; kit fees can only be added to drafts")
        return wb.add_kit_rental(pid, sid, week_start, k["date"], k["units"], k["unit_amount"], k["notes"],
                                 k["files"], apply=apply)
    res = with_wrapbook(run)
    if res is None:
        return
    res["kit"] = k
    emit(res, lambda r: click.echo(
        f"Saved kit/box fee {money(k['total'])} on {k['date']}." if r["applied"] else
        f"Dry run: kit/box fee {k['units']:g} × {money(k['unit_amount'])} = {money(k['total'])} on {k['date']}"
        f"{' with ' + str(len(k['files'])) + ' attachment(s)' if k['files'] else ''}. Add --apply to save."))


@kit.command("list")
@click.option("--project", "project_id", type=int)
@click.argument("submission_id", type=int, required=False)
def kit_list(project_id, submission_id):
    """Kit/box fees on a timecard, with their item lists."""
    pid, sid = project_arg(project_id), timecard_arg(submission_id)

    def run(wb):
        tc = projects.timecard(wb, pid, sid)
        out = []
        for a in tc["allowances"]:
            if a["type"] and "kit" in a["type"].lower() and a["href"]:
                kid = int(a["href"].rstrip("/").split("/")[-1])
                out.append(projects.kit_rental(wb, pid, kid))
        return out
    data = with_wrapbook(run)
    if data is None:
        return

    def human(d):
        if not d:
            click.echo("No kit/box fees on this timecard.")
        for k in d:
            click.echo(f"#{k['kit_id']}  {k['date']}  {money(k['total'])}  {k['status']}  payment {k['payment']}")
            if k["items"]:
                click.echo("    " + k["items"].replace("\n", "\n    "))
    emit(data, human)


@cli.group()
def allowance():
    """Allowance and expense types on a draft timecard."""


@allowance.command("types")
@click.option("--project", "project_id", type=int)
@click.argument("submission_id", type=int, required=False)
def allowance_types(project_id, submission_id):
    """Allowance/expense types this production has enabled for you."""
    pid, sid = project_arg(project_id), timecard_arg(submission_id)
    data = with_wrapbook(lambda wb: projects.timecard_form(wb, pid, sid))
    if data is None:
        return
    if not data["editable"]:
        return handle_error(backend.WrapbookError("Timecard is not a draft; allowance types are listed on drafts only"))
    emit(data["allowance_types"], lambda d: table(
        ["Type", "Kind", "Taxable"], [[t["label"], t["kind"], t["taxable"] or ""] for t in d]))


# ── status ───────────────────────────────────────────────────────────────


@cli.group("status")
def status_grp():
    """Submissions, payments and paystubs."""


@status_grp.command("submissions")
@click.option("--project", "project_id", type=int, help="One project (default: every current project)")
def status_submissions(project_id):
    """Timecard status across projects."""
    def run(wb):
        ids = [project_id] if project_id else [(p["id"], p["name"]) for p in projects.list_projects(wb)["current"]]
        out = []
        for item in ids:
            pid, name = item if isinstance(item, tuple) else (item, None)
            for s in projects.project_details(wb, pid)["submissions"]:
                out.append({"project_id": pid, "project": name, **s})
        return out
    data = with_wrapbook(run)
    if data is None:
        return
    emit(data, lambda d: table(["Project", "Timecard", "Week ending", "Gross", "Status", "Payments"],
                               [[s["project"] or s["project_id"], s["id"], s["week_ending"], money(s["gross"]),
                                 s["status"], s["payments"]] for s in d]))


@status_grp.command("payments")
@click.option("--project", "project_id", type=int)
@click.option("--max-pages", type=int, default=20, show_default=True)
def status_payments(project_id, max_pages):
    """Payments issued to you (net pay, paystub links)."""
    data = with_wrapbook(lambda wb: status.payments(wb, project_id, max_pages))
    if data is None:
        return
    emit(data, lambda d: table(["Payment", "Issued", "Project", "Items", "Status", "Net pay"],
                               [[p["id"], p["issued"], p["project"] or "", p["items"], p["status"], money(p["net_pay"])]
                                for p in d]))


@status_grp.command("paystub")
@click.argument("payment_id", type=int)
@click.option("-o", "--output", default=None, help="PDF path (default ./paystub-<id>.pdf)")
def status_paystub(payment_id, output):
    """Download a paystub PDF."""
    out = output or f"paystub-{payment_id}.pdf"
    data = with_wrapbook(lambda wb: status.download_paystub(wb, payment_id, out))
    if data:
        emit(data, lambda d: click.echo(f"Saved {d['path']} ({d['bytes']:,} bytes)"))


# ── import / export ──────────────────────────────────────────────────────


@cli.group("import")
def import_grp():
    """Bring hours in from other tools."""


@import_grp.command("crewcall")
@click.argument("report_csv", type=click.Path(exists=True, dir_okay=False))
@click.option("--stage", is_flag=True, help="Stage the days for `timecard save`")
def import_crewcall(report_csv, stage):
    """Read a Crew Call job report CSV and preview (or stage) its days."""
    try:
        with open(report_csv, encoding="utf-8-sig") as f:
            report = importers.parse_crewcall_report(f.read())
        days, notes = importers.crewcall_to_days(report)
    except (ValueError, tc_mod.TimeError) as e:
        return handle_error(e)
    sess = get_session()
    week = sess.data.get("week_start")
    if stage:
        for d in days:
            sess.stage(d)
    data = {"job": report["job"], "days": days, "notes": notes, "staged": stage, "pinned_week_start": week}

    def human(r):
        click.echo(f"Crew Call job: {r['job'].get('name')} ({r['job'].get('company')})")
        table(["Date", "Day", "Start", "End", "Meals", "Clock h"],
              [[d["date"], d["source"], d["summary"]["start"], d["summary"]["end"], ", ".join(d["summary"]["meals"]),
                d["summary"]["hours_on_clock"]] for d in r["days"]])
        for n in r["notes"]:
            click.echo(f"- {n}")
        click.echo("Staged. Run `timecard save` to preview." if r["staged"] else "Preview only. Add --stage to stage these days.")
    emit(data, human)


@cli.group("export")
def export_grp():
    """Export what Wrapbook has recorded."""


@export_grp.command("week")
@click.argument("submission_id", type=int, required=False)
@click.option("--project", "project_id", type=int)
@click.option("--format", "fmt", type=click.Choice(["csv", "json"]), default="csv", show_default=True)
@click.option("-o", "--output", default=None, help="File to write (default stdout)")
def export_week(submission_id, project_id, fmt, output):
    """Export a timecard's days and allowances as CSV or JSON."""
    pid, sid = project_arg(project_id), timecard_arg(submission_id)
    tc = with_wrapbook(lambda wb: projects.timecard(wb, pid, sid))
    if tc is None:
        return
    text = status.export_week(tc, fmt)
    if output:
        with open(output, "w", encoding="utf-8") as f:
            f.write(text)
        emit({"path": os.path.abspath(output), "format": fmt, "days": len(tc["days"])},
             lambda d: click.echo(f"Wrote {d['path']}"))
    else:
        click.echo(text)


# ── tax documents / onboarding (read-only) ───────────────────────────────


@cli.group()
def tax():
    """Tax documents: W-2/1099 year-end forms and W-4/state/W-9 withholding forms."""


@tax.command("list")
@click.option("--year", type=int, default=None, help="Only year-end forms for this tax year")
def tax_list(year):
    """List withholding forms and year-end tax forms."""
    data = with_wrapbook(lambda wb: documents.tax_documents(wb))
    if data is None:
        return
    if year:
        data["year_end"] = [d for d in data["year_end"] if d["year"] == year]

    def human(d):
        click.echo("Withholding forms")
        table(["Form"], [[w["form"]] for w in d["withholding"]])
        click.echo("\nYear-end tax forms")
        table(["ID", "Year", "Form"], [[y["id"], y["year"], y["form"]] for y in d["year_end"]])
    emit(data, human)


@tax.command("download")
@click.option("--year", type=int, default=None, help="Tax year (year-end forms)")
@click.option("--kind", type=click.Choice(["all", "year-end", "withholding"]), default="all", show_default=True)
@click.option("--id", "ids", type=int, multiple=True, help="Specific year-end form id(s) from `tax list`")
@click.option("-o", "--output", "out_dir", default="wrapbook-tax", show_default=True, help="Folder for the PDFs")
def tax_download(year, kind, ids, out_dir):
    """Save tax documents as PDFs (e.g. --year 2025 for this filing season's W-2s and 1099s)."""
    data = with_wrapbook(lambda wb: documents.download_tax_documents(wb, out_dir, year, kind, list(ids)))
    if data is None:
        return

    def human(d):
        if not d:
            click.echo("No matching tax documents.")
        for x in d:
            click.echo(f"Saved {x['path']} ({x['bytes']:,} bytes)")
    emit(data, human)


@cli.group()
def onboarding():
    """Onboarding status (start paperwork, I-9, account setup). Completing steps stays in Wrapbook."""


@onboarding.command("status")
@click.option("--project", "project_id", type=int, help="One project (default: all current projects)")
def onboarding_status(project_id):
    """What's done and what's still pending, per project and for your account."""
    data = with_wrapbook(lambda wb: documents.onboarding_status(wb, project_id))
    if data is None:
        return

    def human(d):
        click.echo("Account")
        for k, v in d["account"].items():
            click.echo(f"  {'!' if k in d['account_todo'] else ' '} {k}: {v}")
        click.echo("")
        table(["Project", "Onboarding", "I-9", "Start docs", "Pending signatures"],
              [[p["project"] or p["project_id"], p["onboarding"] or "-", p["i9"] or "-", len(p["startwork"]),
                ", ".join(p["pending_signatures"]) or ""] for p in d["projects"]])
        todo = [p for p in d["projects"] if not p["complete"]]
        for p in todo:
            click.echo(f"\nFinish {p['project']} in Wrapbook: {p['finish_url']}")
    emit(data, human)


@cli.group()
def docs():
    """Project start paperwork (deal memo, NDA, wage notice) and shared documents."""


@docs.command("list")
@click.argument("project_id", type=int, required=False)
def docs_list(project_id):
    """List a project's documents and signature status."""
    pid = project_arg(project_id)
    data = with_wrapbook(lambda wb: documents.project_documents(wb, pid))
    if data is None:
        return

    def human(d):
        click.echo(f"I-9: {d['i9']['status'] if d['i9'] else '-'}")
        table(["Document", "Your signature", "Company signature"],
              [[s["document"], s["your_signature"], s["company_signature"]] for s in d["startwork"]])
        for s in d["shared"]:
            click.echo(f"Shared: {s['name']} ({s['description']})")
    emit(data, human)


@docs.command("download")
@click.argument("project_id", type=int, required=False)
@click.option("-o", "--output", "out_dir", default="wrapbook-docs", show_default=True)
def docs_download(project_id, out_dir):
    """Save a project's start paperwork PDFs."""
    pid = project_arg(project_id)
    data = with_wrapbook(lambda wb: documents.download_project_documents(wb, pid, out_dir))
    if data is not None:
        emit(data, lambda d: [click.echo(f"Saved {x['path']} ({x['bytes']:,} bytes)") for x in d]
             or (not d and click.echo("No downloadable documents.")))


# ── config / session ─────────────────────────────────────────────────────


@cli.group()
def config():
    """Local CLI settings."""


@config.command("show")
def config_show():
    """Show pinned project/timecard, settings and the session file path."""
    sess = get_session()
    data = {k: v for k, v in sess.data.items() if k != "staged"}
    data["staged_days"] = len(sess.staged)
    data["session_file"] = str(sess.path)
    emit(data, lambda d: [click.echo(f"{k}: {v}") for k, v in d.items()])


@config.command("set")
@click.argument("key", type=click.Choice(["writes_verified", "submit_verified"]))
@click.argument("value", type=click.Choice(["true", "false"]))
def config_set(key, value):
    """Set a setting: writes_verified (real saves) or submit_verified (timecard submit, agent requests)."""
    get_session().set_config(key, value == "true")
    emit({key: value == "true"}, lambda d: click.echo(f"{key} = {value}"))


# ── REPL ─────────────────────────────────────────────────────────────────


@cli.command()
def repl():
    """Interactive mode."""
    global _repl_mode
    from wrapbook_cli.utils.repl import Repl

    _repl_mode = True
    ui = Repl(__version__)
    ui.banner()
    root = click.get_current_context().find_root()
    while True:
        sess = get_session()
        label = sess.data.get("project_name") or ""
        if sess.data.get("week_ending"):
            label += f" · w/e {sess.data['week_ending']}"
        try:
            line = ui.read(label, modified=bool(sess.staged))
        except (EOFError, KeyboardInterrupt):
            break
        if not line:
            continue
        if line in ("exit", "quit", "q"):
            break
        if line == "help":
            ui.help({name: (cmd.help or "").splitlines()[0] if cmd.help else "" for name, cmd in cli.commands.items()})
            continue
        try:
            args = shlex.split(line)
            if root.obj.get("json") and "--json" not in args:
                args = ["--json"] + args
            cli.main(args=args, prog_name="wrapbook", standalone_mode=False, obj=dict(root.obj))
        except click.exceptions.Exit:
            pass
        except click.ClickException as e:
            ui.error(e.format_message())
        except SystemExit:
            pass
        except Exception as e:  # keep the REPL alive
            ui.error(str(e))
        if sess._modified:
            sess.save_session()
    if get_session()._modified:
        get_session().save_session()
    ui.goodbye()
    _repl_mode = False


from wrapbook_cli.commands import register_all  # noqa: E402

register_all(cli)


def main():
    cli(obj={})


if __name__ == "__main__":
    main()
