"""Account settings (read-only), paid sick leave, timecard notes and project contacts.

Groups: `account`, `sick-leave`, `notes`, and `project contacts` on the existing
project group. Profile, tax, bank and notification settings are never changed
here. Sick time requests and notes are dry runs unless --apply, and --apply is
gated by require_writes() and the global --dry-run.
"""

from __future__ import annotations

import click

from wrapbook_cli.core import account as acct
from wrapbook_cli.cli import (dry_run, emit, project_arg, require_writes, table, timecard_arg,
                                                with_wrapbook)


def _hrs(v):
    return "-" if v is None else f"{v:g} h"


def register(cli):
    # ── account ──────────────────────────────────────────────────────────

    @cli.group()
    def account():
        """Your Wrapbook account settings (read-only, PII masked)."""

    @account.command("show")
    def account_show():
        """Profile, payment method, tax delivery and login settings. SSN/bank show last 4 only; no DOB."""
        data = with_wrapbook(acct.account_profile)
        if data is None:
            return

        def human(d):
            w, u = d["worker"], d["user"]
            click.echo(f"{w['name']}  ·  {w['email']}")
            click.echo(f"SSN {w['ssn'] or 'not on file'}  ·  phone {'…' + w['phone_last4'] if w['phone_last4'] else '-'}"
                       f"  ·  address {'on file (' + (w['address_state'] or '?') + ')' if w['address_on_file'] else 'missing'}"
                       f"  ·  DOB {'on file' if w['dob_on_file'] else 'missing'}")
            table(["Item", "Status"], [[k, v] for k, v in d["items"].items()])
            click.echo("")
            emails = ", ".join(e["email"] + (" (primary)" if e["primary"] else "") for e in u["emails"])
            click.echo(f"Login emails: {emails or '-'}")
            if u["saved_signature"]:
                click.echo(f"Signature: {u['saved_signature']}")
            click.echo("Edit in Wrapbook: " + ", ".join(f"{k} {v}" for k, v in d["links"].items()))
        emit(data, human)

    @account.command("notifications")
    def account_notifications():
        """Email notification settings (read-only; change them in Wrapbook at /user/subscriptions)."""
        data = with_wrapbook(acct.notification_settings)
        if data is None:
            return
        emit(data, lambda d: table(["Group", "Notification", "On"],
                                   [[n["group"], n["label"], "yes" if n["enabled"] else "no"] for n in d]))

    @account.command("support-files")
    def account_support_files():
        """Files shared with Wrapbook Support: file requests and shared files."""
        data = with_wrapbook(acct.support_files)
        if data is None:
            return

        def human(d):
            for tab in d.values():
                click.echo(f"{tab['label']}:")
                if tab["items"]:
                    for it in tab["items"]:
                        click.echo("  " + "  ".join(str(v) for v in it.values()))
                else:
                    click.echo(f"  {tab['empty_message'] or 'none'}")
        emit(data, human)

    # ── paid sick leave ──────────────────────────────────────────────────

    @cli.group("sick-leave")
    def sick_leave():
        """Paid sick leave: balances, history, and sick time requests."""

    @sick_leave.command("show")
    @click.option("--company", default=None, help="Filter by employer name (substring)")
    @click.option("--all", "show_all", is_flag=True, help="Also list employers with no balance and no eligible project")
    def sick_leave_show(company, show_all):
        """Accrued/available/pending/used hours per employer, eligible projects and past requests."""
        data = with_wrapbook(lambda wb: acct.sick_leave(wb, company))
        if data is None:
            return

        def human(d):
            rows = [c for c in d["companies"]
                    if show_all or company or c["projects"] or any(c[k] for k in ("accrued_ytd", "total_available", "pending", "used_ytd"))]
            if not rows:
                click.echo("No paid sick leave balances.")
            table(["Employer", "Accrued YTD", "Available", "Pending", "Used YTD"],
                  [[c["company"], _hrs(c["accrued_ytd"]), _hrs(c["total_available"]), _hrs(c["pending"]), _hrs(c["used_ytd"])]
                   for c in rows])
            for c in rows:
                for p in c["projects"]:
                    click.echo(f"\n{c['company']} / {p['project']}"
                               f"{' (' + p['status'] + ')' if p['status'] else ''}"
                               f"{'  project ' + str(p['project_id']) if p['project_id'] else ''}"
                               f"  used {_hrs(p['used_to_date'])}, pending {_hrs(p['pending'])}")
                    if p["request_note"]:
                        click.echo(f"  ! {p['request_note']}")
                    if p["history"]:
                        table(["Date", "Rate", "Hours/day", "Status"],
                              [[h["date"], h["rate"], _hrs(h["hours"]), h["status"]] for h in p["history"]])
                    else:
                        click.echo("  No sick time requests.")
            hidden = len(d["companies"]) - len(rows)
            if hidden:
                click.echo(f"\n({hidden} employers with 0 h and no eligible project hidden; --all shows them)")
            if d["inactive_companies"] and show_all:
                click.echo("\nInactive companies")
                table(["Employer", "Accrued", "Used"],
                      [[c["company"], _hrs(c["total_accrued"]), _hrs(c["used"])] for c in d["inactive_companies"]])
        emit(data, human)

    @sick_leave.command("request")
    @click.option("--date", "date_", required=True, help="Sick day, YYYY-MM-DD")
    @click.option("--hours", type=float, required=True, help="Hours for that day")
    @click.option("--notes", default="", help="Optional note (no medical details)")
    @click.option("--location", "location_id", default=None, help="Work location id (default: Wrapbook's first)")
    @click.option("--project", "project_id", type=int)
    @click.option("--apply", is_flag=True, help="Submit the sick time request in Wrapbook")
    def sick_leave_request(date_, hours, notes, location_id, project_id, apply):
        """Request paid sick time on a project. Dry run unless --apply."""
        pid = project_arg(project_id)
        apply = apply and not dry_run()
        if apply:
            require_writes("Submitting a sick time request")
        res = with_wrapbook(lambda wb: acct.sick_leave_request(wb, pid, date_, hours, notes, location_id, apply=apply))
        if res is None:
            return

        def human(r):
            if r["applied"]:
                click.echo(f"Submitted {hours:g} h of sick time on {date_} (HTTP {r.get('response_status')}).")
                return
            click.echo(f"Dry run: {hours:g} h sick time on {r['date_value']} for project {pid} "
                       f"(available {_hrs(r['available_hours'])}, allowed dates "
                       f"{r['allowed_dates'][0] or '?'} to {r['allowed_dates'][1] or '?'}).")
            for p in r["problems"]:
                click.echo(f"! {p}")
            table(["Field", "Value"], r["form_data"])
            click.echo("Add --apply to submit.")
        emit(res, human)

    # ── timecard notes ───────────────────────────────────────────────────

    @cli.group()
    def notes():
        """Notes on a timecard (messages to payroll/production)."""

    @notes.command("list")
    @click.argument("submission_id", type=int, required=False)
    @click.option("--project", "project_id", type=int)
    def notes_list(submission_id, project_id):
        """Notes on a timecard, and whether you can still add one."""
        pid, sid = project_arg(project_id), timecard_arg(submission_id)
        data = with_wrapbook(lambda wb: acct.timecard_notes(wb, pid, sid))
        if data is None:
            return

        def human(d):
            if d["notes"]:
                for n in d["notes"]:
                    click.echo(f"{n['time'] or ''}  {n['author'] or ''}".strip())
                    click.echo("  " + (n["body"] or "").replace("\n", "\n  "))
            else:
                click.echo("No notes on this timecard.")
            click.echo("You can add a note (`notes add`)." if d["can_add"]
                       else f"Read-only: {d['read_only_reason'] or 'notes cannot be added'}")
        emit(data, human)

    @notes.command("add")
    @click.argument("text")
    @click.option("--timecard", "submission_id", type=int)
    @click.option("--project", "project_id", type=int)
    @click.option("--apply", is_flag=True, help="Post the note in Wrapbook")
    def notes_add(text, submission_id, project_id, apply):
        """Add a note to a timecard. Dry run unless --apply."""
        pid, sid = project_arg(project_id), timecard_arg(submission_id)
        apply = apply and not dry_run()
        if apply:
            require_writes("Adding a timecard note")
        res = with_wrapbook(lambda wb: acct.add_note(wb, pid, sid, text, apply=apply))
        if res is None:
            return
        emit(res, lambda r: click.echo(
            f"Posted note on timecard {sid} (HTTP {r.get('response_status')})." if r["applied"]
            else f"Dry run: would post to {r['action']}: {dict(r['form_data']).get('payables_note[body]')!r}. "
                 "Add --apply to post."))

    # ── project contacts (extends the existing project group) ────────────

    project = cli.commands["project"]

    @project.command("contacts")
    @click.argument("project_id", type=int, required=False)
    def project_contacts(project_id):
        """Production point of contact, and how to request adding an agent."""
        pid = project_arg(project_id)
        data = with_wrapbook(lambda wb: acct.project_contacts(wb, pid))
        if data is None:
            return

        def human(d):
            if d["contacts"]:
                table(["Contact", "Email"], [[c["role"], c["email"]] for c in d["contacts"]])
            else:
                click.echo("No project contact listed.")
            if d.get("agent_request_url"):
                click.echo(f"Request to add an agent: https://app.wrapbook.com{d['agent_request_url']}"
                           f" (asks for {', '.join(d.get('agent_request_form', {}).get('fields', [])) or 'agent email'})")
        emit(data, human)
