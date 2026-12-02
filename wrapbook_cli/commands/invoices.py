"""Plugin: contractor invoices, PCards and the agent (representation) request.

On Wrapbook's worker side a contractor's invoice is the weekly submission of an
"Invoice based payment" deal; see core/invoices.py and notes/invoices.md.
"""

import click

from wrapbook_cli.core import invoices as inv_mod
from wrapbook_cli.cli import (dry_run, emit, money, project_arg, require_writes, table,
                                                 with_wrapbook)


def _invoice_project(wb, project_id, invoice_id):
    return project_id or inv_mod.find_invoice_project(wb, invoice_id)


def register(cli):
    @cli.group()
    def invoice():
        """Contractor invoices (weekly expense submissions on invoice-based deals)."""

    @invoice.command("list")
    @click.option("--project", "project_id", type=int, help="One project (default: every invoice-based project)")
    def invoice_list(project_id):
        """Invoices on your contractor (invoice-based) projects."""
        data = with_wrapbook(lambda wb: inv_mod.list_invoices(wb, project_id))
        if data is None:
            return

        def human(d):
            if not d:
                click.echo("No invoice-based (contractor) projects among your current projects.")
                return
            table(["Project", "Invoice", "Week ending", "Items", "Gross", "Status", "Payments", "Created"],
                  [[i["project"] or i["project_id"], i["invoice_id"], i["week_ending"], i["items"] or "",
                    money(i["gross"]), i["status"], i["payments"] or "", i["created"]] for i in d])
        emit(data, human)

    @invoice.command("show")
    @click.argument("invoice_id", type=int)
    @click.option("--project", "project_id", type=int, help="Project id (default: found automatically)")
    @click.option("--no-items", is_flag=True, help="Skip opening each line item (faster)")
    def invoice_show(invoice_id, project_id, no_items):
        """One invoice: week, status, line items, amounts and payments."""
        data = with_wrapbook(lambda wb: inv_mod.get_invoice(
            wb, _invoice_project(wb, project_id, invoice_id), invoice_id, details=not no_items))
        if data is None:
            return

        def human(d):
            click.echo(f"Invoice {d['invoice_id']}  week ending {d['week_ending']}  {d['status']}")
            click.echo(f"  {d['deal']}")
            click.echo(f"  Gross {money(d['gross'])}  (items {money(d['items_total'])})  payments {d['payments'] or '-'}"
                       f"  created {d['created']}")
            for n in d["notices"]:
                click.echo(f"  ! {n}")
            if d["items"]:
                table(["Date", "Type", "Units", "Total", "Status", "Payment", "Paystub"],
                      [[i["date"], i["type"], i["units"], money(i["total"]), i["status"], i["payment"],
                        i.get("payment_id") or ""] for i in d["items"]])
                for i in d["items"]:
                    if i.get("notes"):
                        click.echo(f"  {i['type']} {i['date']}: " + i["notes"].replace("\n", " / "))
            else:
                click.echo("  No line items.")
        emit(data, human)

    @invoice.command("download")
    @click.argument("invoice_id", type=int)
    @click.option("--project", "project_id", type=int)
    @click.option("-o", "--output", default=None, help="PDF path (default ./invoice-<id>.pdf)")
    def invoice_download(invoice_id, project_id, output):
        """Save the PDF(s) for an invoice. Wrapbook only has paystub PDFs for workers, one per payment."""
        out = output or f"invoice-{invoice_id}.pdf"
        data = with_wrapbook(lambda wb: inv_mod.download_invoice(
            wb, _invoice_project(wb, project_id, invoice_id), invoice_id, out))
        if data:
            emit(data, lambda d: [click.echo(f"Saved {f['path']} ({f['bytes']:,} bytes, payment {f['payment_id']})")
                                  for f in d["files"]])

    @invoice.command("weeks")
    @click.option("--project", "project_id", type=int)
    def invoice_weeks(project_id):
        """Weeks Wrapbook lets you start a new invoice for."""
        pid = project_arg(project_id)
        data = with_wrapbook(lambda wb: inv_mod.new_invoice_form(wb, pid))
        if data is None:
            return
        emit(data, lambda d: table(["Start date", "Week ending"], [[w["start_date"], w["week_ending"]] for w in d["weeks"]])
             if d["available"] else click.echo("No new-invoice form on this project."))

    @invoice.command("new")
    @click.argument("start_date")
    @click.option("--project", "project_id", type=int)
    @click.option("--apply", is_flag=True, help="Actually create the invoice in Wrapbook")
    def invoice_new(start_date, project_id, apply):
        """Start a week's invoice (START_DATE = week start from `invoice weeks`). Dry run unless --apply."""
        pid = project_arg(project_id)
        apply = apply and not dry_run()
        if apply:
            require_writes("Creating an invoice")
        data = with_wrapbook(lambda wb: inv_mod.create_invoice(wb, pid, start_date, apply=apply))
        if data is None:
            return
        emit(data, lambda d: click.echo(
            f"Created invoice {d.get('invoice_id')} for week ending {d['week_ending']}." if d["applied"] else
            f"Dry run: would POST {d['action']} start_date={d['start_date']} (week ending {d['week_ending']}). "
            "Add --apply to create it, then add expenses/kit fees to it."))

    @cli.group()
    def pcard():
        """Production-issued PCards."""

    @pcard.command("status")
    def pcard_status():
        """Whether this account has any PCard (none so far: Wrapbook shows no PCard pages)."""
        data = with_wrapbook(lambda wb: inv_mod.pcard_status(wb))
        if data:
            emit(data, lambda d: click.echo(d["message"] + "".join(f"\n  {l['text']}  {l['href']}" for l in d["links"])))

    @cli.group()
    def agent():
        """Agent (representation) requests."""

    @agent.command("request")
    @click.argument("agent_email")
    @click.option("--project", "project_id", type=int)
    @click.option("--apply", is_flag=True, help="Send the request (Wrapbook notifies the production company)")
    def agent_request(agent_email, project_id, apply):
        """Ask the production to add your agent. Dry run unless --apply."""
        pid = project_arg(project_id)
        apply = apply and not dry_run()
        if apply:
            require_writes("Requesting an agent", submit=True)
        data = with_wrapbook(lambda wb: inv_mod.request_agent(wb, pid, agent_email, apply=apply))
        if data is None:
            return
        emit(data, lambda d: click.echo(
            f"Sent agent request for {agent_email} on {d['project']}." if d["applied"] else
            f"Dry run: would POST {d['action']} with agent email {agent_email} ({d['project']}). "
            "Add --apply to notify the production company."))
