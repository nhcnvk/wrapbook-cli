"""Minimal interactive prompt for the wrapbook-cli REPL (prompt_toolkit when available)."""

from __future__ import annotations

import os
import sys
from pathlib import Path

import click

HISTORY = Path(os.environ.get("WRAPBOOK_CLI_HOME", str(Path.home() / ".config" / "wrapbook-cli"))) / "history"


class Repl:
    def __init__(self, version: str):
        self.version = version
        self._session = None
        try:
            from prompt_toolkit import PromptSession
            from prompt_toolkit.auto_suggest import AutoSuggestFromHistory
            from prompt_toolkit.history import FileHistory

            HISTORY.parent.mkdir(parents=True, exist_ok=True)
            if sys.stdin.isatty():
                self._session = PromptSession(history=FileHistory(str(HISTORY)),
                                              auto_suggest=AutoSuggestFromHistory())
        except ImportError:
            pass

    def banner(self):
        click.secho(f"wrapbook-cli {self.version}", bold=True)
        click.echo("Type a command (e.g. `project list`), `help`, or `quit`.")

    def read(self, context: str = "", modified: bool = False) -> str:
        label = f"wrapbook{f' [{context}]' if context else ''}{'*' if modified else ''} > "
        if self._session is not None:
            return self._session.prompt(label).strip()
        return input(label).strip()

    def help(self, commands: dict[str, str]):
        width = max(map(len, commands), default=0)
        for name, desc in sorted(commands.items()):
            click.echo(f"  {name.ljust(width)}  {desc}")

    def error(self, msg: str):
        click.secho(f"✗ {msg}", fg="red", err=True)

    def goodbye(self):
        click.echo("Bye.")
