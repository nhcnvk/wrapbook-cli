"""Plugin: earnings. Paystub breakdowns, yearly totals, accounting export and PDF batch download.

Read-only: every command here only GETs pages from Wrapbook.
"""

from __future__ import annotations

import datetime
import os

import click

from wrapbook_cli.core import earnings as earn
from wrapbook_cli.cli import emit, handle_error, money, table, with_wrapbook


def _year(year):
    return year or datetime.date.today().year


def _wrap(fn):
    """with_wrapbook, plus clean exits for earnings-specific errors."""
    def run(wb):
        try:
            return fn(wb)
        except earn.EarningsError as e:
            handle_error(e)
            return None
        except Exception as e:  # noqa: BLE001 - CDP/Playwright failures become a clean error
            if type(e).__module__.startswith("playwright"):
                handle_error(e)
                return None
            raise
    return with_wrapbook(run)


def register(cli):
    @cli.group("earnings")
    def earnings_grp():
        """Paystub detail, yearly totals and accounting exports (read-only)."""

    @earnings_grp.command("stub")
    @click.argument("payment_id", type=int)
    @click.option("--no-detail", is_flag=True,
                  help="Skip the linked timecards/kit fees (faster; gross is shown as one line)")
    def earnings_stub(payment_id, no_detail):
        """Parsed paystub: earnings lines, taxes, deductions, net, linked items."""
        data = _wrap(lambda wb: earn.paystub(wb, payment_id, detail=not no_detail))
        if data is None:
            return

        def human(d):
            click.echo(f"Payment {d['payment_id']}  ·  check date {d['check_date']}  ·  {d['status']}")
            click.echo(f"{d['entity']}  ·  {d['project']}  ·  {d['job_title']} ({d['classification']})")
            if d["period_start"]:
                click.echo(f"Work period {d['period_start']} to {d['period_end']}")
            click.echo("\nEarnings")
            lines = d.get("earnings_detail") or d["linked_items"] or d["earnings"]
            table(["Type", "Item", "Hours", "Amount"],
                  [[x.get("type", ""), x["label"], x.get("hours") or "", money(x["amount"])] for x in lines])
            if d["deductions"]:
                click.echo("\nTaxes & deductions")
                table(["Category", "Item", "Amount"],
                      [[x["category"], x["label"], money(x["amount"])] for x in d["deductions"]])
            if d.get("unitemized_deductions"):
                click.echo(f"Deductions not itemised on this stub: {money(d['unitemized_deductions'])}")
            click.echo(f"\nGross {money(d['gross'])}  ·  taxes {money(d['taxes_total'])}  ·  "
                       f"total deductions {money(d['total_deductions'])}  ·  net {money(d['net'])}")
            for p in d["payments"]:
                click.echo(f"{p['method']}: {p['status']}  {money(p['amount'])}")
            for n in d.get("detail_notes", []):
                click.echo(f"! {n}")
            if d["check"]["net_matches"] is False:
                click.echo("! Net does not equal gross minus deductions on this stub")
            click.echo("(Wrapbook shows no YTD figures on paystubs; use `earnings summary` for year totals.)")
        emit(data, human)

    @earnings_grp.command("summary")
    @click.option("--year", type=int, default=None, help="Calendar year by check date (default: this year)")
    def earnings_summary(year):
        """Totals for a year by production entity and project, with the kit-rental W-9/1099-MISC flag."""
        y = _year(year)
        data = _wrap(lambda wb: earn.earnings_summary(wb, y))
        if data is None:
            return

        def human(d):
            t = d["totals"]
            click.echo(f"{d['year']}: {t['payments']} payments  ·  gross {money(t['gross'])}  ·  taxes "
                       f"{money(t['taxes'])}  ·  net {money(t['net'])}  ·  kit/box {money(t['kit_rentals'])}")
            if not d["entities"]:
                click.echo("No payments in this year.")
                return
            click.echo("")
            table(["Production entity", "Pays", "Gross", "Wages", "Kit/box", "Other allow.", "Taxes", "Net", "W-9/1099"],
                  [[e["entity"], e["payments"], money(e["gross"]), money(e["wages"]), money(e["kit_rentals"]),
                    money(e["other_allowances"]), money(e["taxes"]), money(e["net"]),
                    "YES" if e["w9_1099_misc"] else ""] for e in d["entities"]])
            click.echo("\nBy project")
            table(["Production entity", "Project", "Pays", "Gross", "Kit/box", "Net"],
                  [[e["entity"], p["project"], p["payments"], money(p["gross"]), money(p["kit_rentals"]), money(p["net"])]
                   for e in d["entities"] for p in e["projects"]])
            if d["w9_1099_misc_entities"]:
                click.echo(f"\n! Kit/box rentals of {money(d['w9_threshold'])}+ this year from: "
                           f"{', '.join(d['w9_1099_misc_entities'])}. Wrapbook asks for a W-9 and issues a 1099-MISC.")
            if not d["matches_payments_list"]:
                click.echo(f"! Stub net total differs from the payments list ({money(d['payments_list_net'])})")
            if d["unreconciled"]:
                click.echo(f"! Stubs where net != gross - deductions: {d['unreconciled']}")
        emit(data, human)

    @earnings_grp.command("export")
    @click.option("--year", type=int, required=True)
    @click.option("--format", "fmt", type=click.Choice(["csv", "json"]), default="csv", show_default=True)
    @click.option("-o", "--output", required=True, help="File to write ('-' for stdout)")
    @click.option("--detail", is_flag=True,
                  help="Split wages into regular / overtime / meal penalty from the linked timecards (slower)")
    def earnings_export(year, fmt, output, detail):
        """One row per paystub line (date, entity, project, type, amount); a stub's rows sum to its net."""
        res = _wrap(lambda wb: earn.export_year(wb, year, fmt, detail=detail))
        if res is None:
            return
        text, rows = res
        if output == "-":
            click.echo(text, nl=False)
            return
        os.makedirs(os.path.dirname(os.path.abspath(output)), exist_ok=True)
        with open(output, "w", newline="") as f:
            f.write(text)
        info = {"path": os.path.abspath(output), "format": fmt, "rows": len(rows),
                "payments": len({r["payment_id"] for r in rows}), "year": year}
        emit(info, lambda d: click.echo(f"Wrote {d['rows']} rows for {d['payments']} payments to {d['path']}"))

    @earnings_grp.command("stubs")
    @click.option("--year", type=int, required=True)
    @click.option("-o", "--output-dir", "out_dir", required=True, help="Directory for the PDFs")
    @click.option("--overwrite", is_flag=True, help="Re-download files that already exist")
    def earnings_stubs(year, out_dir, overwrite):
        """Download every paystub PDF for a year as <date>-<entity>-<id>.pdf."""
        data = _wrap(lambda wb: earn.download_year_pdfs(wb, year, out_dir, overwrite=overwrite))
        if data is None:
            return

        def human(d):
            new = [x for x in d if not x["skipped"]]
            click.echo(f"{len(new)} downloaded, {len(d) - len(new)} already there, in {os.path.abspath(out_dir)}")
            for x in d:
                click.echo(f"  {os.path.basename(x['path'])}{'  (kept)' if x['skipped'] else ''}")
        emit(data, human)
