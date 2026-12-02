"""Local CLI state: the pinned project/timecard and staged (unsaved) day edits.

Wrapbook itself is the source of truth. This file only remembers what the user
is working on between one-shot commands, and holds day edits until
`timecard save --apply` sends them.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

STATE_DIR = Path(os.environ.get("WRAPBOOK_CLI_HOME", str(Path.home() / ".config" / "wrapbook-cli")))
DEFAULT_PATH = STATE_DIR / "session.json"


def _locked_save_json(path, data, **dump_kwargs) -> None:
    """Atomically write JSON with exclusive file locking."""
    try:
        f = open(path, "r+")
    except FileNotFoundError:
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        f = open(path, "w")
    with f:
        _locked = False
        try:
            import fcntl

            fcntl.flock(f.fileno(), fcntl.LOCK_EX)
            _locked = True
        except (ImportError, OSError):
            pass
        try:
            f.seek(0)
            f.truncate()
            json.dump(data, f, **dump_kwargs)
            f.flush()
        finally:
            if _locked:
                fcntl.flock(f.fileno(), fcntl.LOCK_UN)


class Session:
    def __init__(self, path: str | os.PathLike | None = None):
        self.path = Path(path) if path else DEFAULT_PATH
        self.data = {"project_id": None, "project_name": None, "submission_id": None,
                     "week_ending": None, "week_start": None, "staged": {}, "config": {}}
        self._modified = False
        if self.path.exists():
            try:
                self.data.update(json.loads(self.path.read_text() or "{}"))
            except json.JSONDecodeError:
                pass

    # pinning -------------------------------------------------------------
    def use_project(self, project_id: int, name: str | None = None):
        if self.data.get("project_id") != project_id:
            self.data.update({"submission_id": None, "week_ending": None, "week_start": None, "staged": {}})
        self.data["project_id"], self.data["project_name"] = project_id, name
        self._modified = True

    def use_timecard(self, submission_id: int, week_ending: str | None = None, week_start: str | None = None):
        if self.data.get("submission_id") != submission_id:
            self.data["staged"] = {}
        self.data.update({"submission_id": submission_id, "week_ending": week_ending, "week_start": week_start})
        self._modified = True

    def require(self, key: str):
        v = self.data.get(key)
        if v is None:
            hint = {"project_id": "`project use <id>`", "submission_id": "`timecard use <id>`"}.get(key, key)
            raise click_error(f"No {key.replace('_id', '')} selected. Run {hint} first (or pass it as an option).")
        return v

    # staging -------------------------------------------------------------
    def stage(self, day: dict):
        self.data.setdefault("staged", {})[day["date"]] = day
        self._modified = True

    def unstage(self, date: str | None = None):
        if date:
            self.data.get("staged", {}).pop(date, None)
        else:
            self.data["staged"] = {}
        self._modified = True

    @property
    def staged(self) -> list[dict]:
        return [self.data["staged"][k] for k in sorted(self.data.get("staged", {}))]

    # config --------------------------------------------------------------
    def get_config(self, key, default=None):
        return self.data.setdefault("config", {}).get(key, default)

    def set_config(self, key, value):
        self.data.setdefault("config", {})[key] = value
        self._modified = True

    def save_session(self):
        _locked_save_json(self.path, self.data, indent=2)
        try:
            os.chmod(self.path, 0o600)
        except OSError:
            pass
        self._modified = False


def click_error(msg):
    import click

    return click.UsageError(msg)
