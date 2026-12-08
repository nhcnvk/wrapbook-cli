"""invite list / invite accept."""

import click

from wrapbook_cli.cli import dry_run, emit, handle_error, require_writes, table, with_wrapbook
from wrapbook_cli.core import invites as inv


def register(cli):
    @cli.group()
    def invite():
        """Pending project invites."""

    @invite.command("list")
    def invite_list():
        """Project invites waiting for you to accept."""
        data = with_wrapbook(inv.pending)
        if data is None:
            return
        emit(data, lambda d: table(["Token", "Project", "Company", "Job", "Dates", "Rate"],
                                   [[i["token"][:8] + "…", i["project"], i["company"], i["job_title"], i["dates"], i["rate"]]
                                    for i in d]) if d else click.echo("No pending invites."))

    @invite.command("accept")
    @click.argument("which")
    @click.option("--apply", is_flag=True, help="Actually accept the invite")
    def invite_accept(which, apply):
        """Accept an invite (WHICH = token, or part of the project/company name). Preview unless --apply."""
        apply = apply and not dry_run()
        if apply:
            require_writes("Accepting an invite")

        def run(wb):
            item = inv.find(inv.pending(wb), which)
            if not apply:
                return {"applied": False, "invite": item}
            return {"applied": True, "invite": item, **inv.accept(wb, item)}
        try:
            res = with_wrapbook(run)
        except ValueError as e:
            return handle_error(e)
        if res is None:
            return
        i = res["invite"]
        emit(res, lambda r: click.echo(
            f"Accepted {i['project']} ({i['company']}). Wrapbook opened {r['landed_on']}." if r["applied"] else
            f"Would accept {i['project']} ({i['company']}), {i['job_title']}, {i['dates']}, {i['rate']}. Add --apply to accept."))
