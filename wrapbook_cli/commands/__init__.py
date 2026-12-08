"""Command-group plugins. Each module defines `register(cli)` and owns its own group(s).

Shared helpers for plugins live in wrapbook_cli (emit, table, money, with_wrapbook,
handle_error, require_writes, dry_run, project_arg, timecard_arg, get_session).
"""

import importlib

PLUGINS = ["allowances_ext", "earnings", "account", "invoices", "invites"]


def register_all(cli):
    for name in PLUGINS:
        mod = importlib.import_module(f"wrapbook_cli.commands.{name}")
        mod.register(cli)
