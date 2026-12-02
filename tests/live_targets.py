"""Live test targets, discovered from whichever Wrapbook account the dedicated Chrome is logged in to.

Nothing account-specific is hard-coded in the tests. Each target can be overridden with
an environment variable; otherwise it is discovered once and cached in
$WRAPBOOK_CLI_HOME/test-targets.json (delete the file to re-discover).

  WRAPBOOK_TEST_PROJECT / WRAPBOOK_TEST_TIMECARD   an editable draft timecard
  WRAPBOOK_TEST_PAID          "pid/sid,pid/sid"    paid timecards with days
  WRAPBOOK_TEST_KIT           "pid/kit_id"         an existing kit/box fee
  WRAPBOOK_TEST_ALLOWANCES    "pid/sid"            a timecard with several allowances
  WRAPBOOK_TEST_CONTRACTOR    pid                  an "Invoice based payment" project
  WRAPBOOK_TEST_EMPLOYEE      pid                  an employee project

If the browser isn't reachable, placeholders (0) are returned so collection still works
and the live tests fail with a clear message instead of being skipped.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

CACHE = Path(os.environ.get("WRAPBOOK_CLI_HOME", str(Path.home() / ".config" / "wrapbook-cli"))) / "test-targets.json"
PLACEHOLDER = {"draft": [0, 0], "paid": [[0, 0]], "kit": [0, 0], "allowances": [0, 0], "contractor": 0, "employee": 0}

_cached: dict | None = None


def _pair(v: str) -> list[int]:
    a, b = v.split("/")
    return [int(a), int(b)]


def _discover() -> dict:
    from wrapbook_cli.core import projects
    from wrapbook_cli.utils import wrapbook_backend as backend

    found: dict = {"draft": None, "paid": [], "kit": None, "allowances": None, "contractor": None, "employee": None}
    best_allowances = 0
    with backend.Wrapbook() as wb:
        listing = projects.list_projects(wb)["current"]
        for p in listing:
            if found["contractor"] is None and (p["rate"] or "").lower().startswith("invoice"):
                found["contractor"] = p["id"]
            if found["employee"] is None and (p["deal"] or "").startswith("Employee"):
                found["employee"] = p["id"]
        for p in listing:
            for s in projects.project_details(wb, p["id"])["submissions"]:
                if s["editable"] and found["draft"] is None:
                    found["draft"] = [p["id"], s["id"]]
                if s["status"] == "Paid" and s["days"] and len(found["paid"]) < 2:
                    found["paid"].append([p["id"], s["id"]])
                n = int(s["allowances"]) if (s["allowances"] or "").isdigit() else 0
                if n and (found["kit"] is None or n > best_allowances):
                    tc = projects.timecard(wb, p["id"], s["id"])
                    if n > best_allowances:
                        best_allowances, found["allowances"] = n, [p["id"], s["id"]]
                    if found["kit"] is None:
                        for a in tc["allowances"]:
                            if a["href"] and "/kit-rentals/" in a["href"]:
                                found["kit"] = [p["id"], int(a["href"].rstrip("/").split("/")[-1])]
                                break
            if all(found[k] for k in ("draft", "kit", "allowances")) and len(found["paid"]) >= 2 and best_allowances >= 2:
                break
    return {k: (v if v else PLACEHOLDER[k]) for k, v in found.items()}


def get() -> dict:
    global _cached
    if _cached is not None:
        return _cached
    data = None
    if CACHE.exists():
        try:
            data = json.loads(CACHE.read_text())
        except json.JSONDecodeError:
            data = None
    if data is None:
        try:
            data = _discover()
            CACHE.parent.mkdir(parents=True, exist_ok=True)
            CACHE.write_text(json.dumps(data))
        except Exception as e:  # browser down: placeholders, live tests will fail loudly
            print(f"[live_targets] discovery failed ({type(e).__name__}: {e}); using placeholders")
            data = dict(PLACEHOLDER)
    env = os.environ
    if env.get("WRAPBOOK_TEST_PROJECT") and env.get("WRAPBOOK_TEST_TIMECARD"):
        data["draft"] = [int(env["WRAPBOOK_TEST_PROJECT"]), int(env["WRAPBOOK_TEST_TIMECARD"])]
    if env.get("WRAPBOOK_TEST_PAID"):
        data["paid"] = [_pair(x) for x in env["WRAPBOOK_TEST_PAID"].split(",")]
    for key, var in (("kit", "WRAPBOOK_TEST_KIT"), ("allowances", "WRAPBOOK_TEST_ALLOWANCES")):
        if env.get(var):
            data[key] = _pair(env[var])
    for key, var in (("contractor", "WRAPBOOK_TEST_CONTRACTOR"), ("employee", "WRAPBOOK_TEST_EMPLOYEE")):
        if env.get(var):
            data[key] = int(env[var])
    _cached = data
    return data
