#!/usr/bin/env python3
"""Parser parity harness: Python wrapbook_cli parsers vs the Rust `wrapbook-cli debug parse`.

Needs the Python implementation (git tag v1-python), which is no longer in this tree:

    git worktree add ../wrapbook-cli-py v1-python
    python3 -m venv ../wrapbook-cli-py/.venv && ../wrapbook-cli-py/.venv/bin/pip install -e ../wrapbook-cli-py
    cargo build
    ../wrapbook-cli-py/.venv/bin/python tools/parity.py [--py-repo ../wrapbook-cli-py] [--all] [--redact] \\
        [--py-tests ../wrapbook-cli-py/tests] [PATH ...]

Run it with that venv's Python (it imports wrapbook_cli and bs4). The Python checkout is taken from
`--py-repo` or $WRAPBOOK_PY_REPO (default: ../wrapbook-cli-py next to this repo).

PATH is an HTML/CSV file or a directory of them. `--py-tests DIR` also feeds in every
module-level string constant of DIR/test_*.py (the synthetic fixtures) plus DIR/fixtures/.

Each input is mapped to the parsers that apply to it by name pattern. With `--all` every
parser runs on every input; then a case where both implementations raise counts as a match.
JSON is compared deeply: floats within 1e-9, int vs float reported as "type" mismatches,
dict key order on its own as "order" (some Python dicts are built from sets, so their order
depends on PYTHONHASHSEED; run with PYTHONHASHSEED=0 for stable output).
`--redact` hides values in the diff output (use it on private captures).
"""

from __future__ import annotations

import argparse
import importlib
import json
import math
import os
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PY_REPO_DEFAULT = os.environ.get("WRAPBOOK_PY_REPO") or str(ROOT.parent / "wrapbook-cli-py")

# Python name -> (module under wrapbook_cli, input kind). Must match `debug parsers`.
PARSERS = {
    "parse_projects": ("core.parse", "html"),
    "parse_project_details": ("core.parse", "html"),
    "parse_timecard": ("core.parse", "html"),
    "parse_timecard_form": ("core.parse", "html"),
    "parse_new_timecard_options": ("core.parse", "html"),
    "parse_kit_rental": ("core.parse", "html"),
    "parse_payments": ("core.parse", "html"),
    "next_page_link": ("core.parse", "html"),
    "parse_withholding_forms": ("core.parse", "html"),
    "parse_year_end_forms": ("core.parse", "html"),
    "parse_project_documents": ("core.parse", "html"),
    "parse_onboarding_flags": ("core.parse", "html"),
    "parse_worker_profile": ("core.parse", "html"),
    "parse_allowance_form": ("core.allowances_ext", "html"),
    "parse_allowance_view": ("core.allowances_ext", "html"),
    "parse_paystub": ("core.earnings", "html"),
    "parse_timecard_wages": ("core.earnings", "html"),
    "total_pages": ("core.earnings", "html"),
    "parse_worker_header": ("core.account", "html"),
    "parse_worker_links": ("core.account", "html"),
    "parse_user_settings": ("core.account", "html"),
    "parse_notification_settings": ("core.account", "html"),
    "parse_support_files": ("core.account", "html"),
    "parse_sick_leave": ("core.account", "html"),
    "parse_sick_leave_form": ("core.account", "html"),
    "parse_notes_drawer": ("core.account", "html"),
    "parse_notes": ("core.account", "html"),
    "parse_notes_count": ("core.account", "html"),
    "parse_project_contacts": ("core.account", "html"),
    "parse_agent_request_form": ("core.account", "html"),
    "parse_project_header": ("core.invoices", "html"),
    "parse_invoice": ("core.invoices", "html"),
    "parse_item": ("core.invoices", "html"),
    "parse_new_invoice_form": ("core.invoices", "html"),
    "parse_agent_form": ("core.invoices", "html"),
    "pcard_links": ("core.invoices", "html"),
    "parse_invites": ("core.invites", "html"),
    "steps": ("core.onboarding_flow", "html"),
    "parse_crewcall_report": ("core.importers", "csv"),
    "soup_lines": ("core.parse", "html"),  # diagnostic: the soup's text lines
    "crewcall_to_days": ("core.importers", "csv"),
}

# Name pattern (matched against the lowercased file / fixture name) -> parsers that apply.
PATTERNS = [
    (r"crewcall|_csv", ["parse_crewcall_report", "crewcall_to_days"]),
    (r"pending_invites|invite", ["parse_invites"]),
    (r"onboarding/|personal-details|startwork|review|onboarding", ["steps", "parse_onboarding_flags"]),
    (r"kit_rentals_new|allowance|mileage_form|per_diem_form|edit_form", ["parse_allowance_form"]),
    (r"mileage_view|per_diem_view|declined_view", ["parse_allowance_view"]),
    (r"kit_rentals_\d+|kit_html", ["parse_kit_rental", "parse_allowance_view"]),
    (r"submissions_new|new_tc", ["parse_new_timecard_options"]),
    (r"submissions_\d+_edit|form_html", ["parse_timecard_form"]),
    (r"submissions_\d+(\.html)?$|timecard_html", ["parse_timecard", "parse_timecard_wages", "parse_notes_count"]),
    (r"documents|docs_html", ["parse_project_documents"]),
    (r"projects_\d+_payments|worker_payments|payments_html", ["parse_payments", "next_page_link", "total_pages"]),
    (r"tax_documents|withholding|year_end", ["parse_withholding_forms", "parse_year_end_forms"]),
    (r"details", ["parse_project_details", "parse_project_header", "parse_project_contacts", "parse_onboarding_flags"]),
    (r"u_projects(\.html)?$|projects_html", ["parse_projects"]),
    (r"u_worker(\.html)?$|worker_html|profile_html", ["parse_worker_profile", "parse_worker_header", "parse_worker_links"]),
    (r"user_html", ["parse_user_settings"]),
    (r"subscriptions", ["parse_notification_settings"]),
    (r"files_html", ["parse_support_files"]),
    (r"pto_form", ["parse_sick_leave_form"]),
    (r"pto_html", ["parse_sick_leave"]),
    (r"notes_drawer", ["parse_notes_drawer"]),
    (r"notes_(empty|filled)", ["parse_notes"]),
    (r"agent_form", ["parse_agent_request_form", "parse_agent_form"]),
    (r"header_html", ["parse_project_header"]),
    (r"invoice_html", ["parse_invoice"]),
    (r"item_html", ["parse_item"]),
    (r"new_form_html", ["parse_new_invoice_form"]),
    (r"nav_html", ["pcard_links"]),
    (r"stub_html|_cards", ["parse_paystub"]),
    (r"paginated", ["total_pages", "next_page_link"]),
]


def parsers_for(name: str) -> list[str]:
    n = name.lower()
    out: list[str] = []
    for pat, ps in PATTERNS:
        if re.search(pat, n):
            out += [p for p in ps if p not in out]
    return out


# ── inputs ────────────────────────────────────────────────────────────────

def collect(paths: list[str], py_tests: str | None) -> list[tuple[str, str]]:
    """[(label, text)] for every input."""
    items: list[tuple[str, str]] = []

    def add_file(p: Path, label: str | None = None):
        if p.read_bytes()[:5] == b"%PDF-":
            print(f"! skipping {label or p}: a PDF, not HTML", file=sys.stderr)
            return
        items.append((label or str(p), p.read_text(encoding="utf-8", errors="replace")))

    def add_path(p: Path, label_base: Path | None = None):
        if p.is_dir():
            for f in sorted(p.rglob("*")):
                if f.is_file() and f.suffix.lower() in (".html", ".htm", ".csv"):
                    add_file(f, f"{p.name}/{f.relative_to(p)}")
        elif p.is_file():
            add_file(p, f"{p.parent.name}/{p.name}")

    if py_tests:
        d = Path(py_tests).resolve()
        sys.path.insert(0, str(d.parent))
        for f in sorted(d.glob("test_*.py")):
            try:
                mod = importlib.import_module(f"{d.name}.{f.stem}")
            except Exception as e:  # noqa: BLE001
                print(f"! could not import {f.name}: {e}", file=sys.stderr)
                continue
            for k, v in vars(mod).items():
                if k.isupper() and isinstance(v, str) and len(v) > 40 and ("<" in v or "," in v):
                    items.append((f"{f.stem}.{k}", v))
        if (d / "fixtures").is_dir():
            add_path(d / "fixtures")
    for p in paths:
        add_path(Path(p))
    return items


def mutants(items: list[tuple[str, str]], n: int) -> list[tuple[str, str]]:
    """Variants of each HTML input with one element (and its subtree) removed, spread evenly."""
    from bs4 import BeautifulSoup

    out = []
    for label, text in items:
        if label.lower().endswith(".csv") or label.endswith("_CSV"):
            continue
        count = len(BeautifulSoup(text, "lxml").find_all(True))
        step = max(1, count // n)
        for i in range(2, count, step):  # skip <html> and <body>
            soup = BeautifulSoup(text, "lxml")
            els = soup.find_all(True)
            if i >= len(els) or els[i].name in ("html", "body", "head"):
                continue
            els[i].decompose()
            out.append((f"{label}~del{i}", str(soup)))
    return out


# ── running ───────────────────────────────────────────────────────────────

class Raised:
    def __init__(self, kind: str, msg: str):
        self.kind, self.msg = kind, msg

    def __repr__(self):
        return f"<raised {self.kind}>"


def run_python(parser: str, text: str):
    module, _ = PARSERS[parser]
    mod = importlib.import_module(f"wrapbook_cli.{module}")
    try:
        if parser == "soup_lines":
            res = [ln.strip() for ln in mod._soup(text).get_text("\n").splitlines() if ln.strip()]
        elif parser == "crewcall_to_days":
            res = mod.crewcall_to_days(mod.parse_crewcall_report(text))
        else:
            res = getattr(mod, parser)(text)
        return json.loads(json.dumps(res))
    except Exception as e:  # noqa: BLE001
        return Raised(type(e).__name__, str(e))


def run_rust(binary: str, parser: str, path: str):
    p = subprocess.run([binary, "debug", "parse", parser, path], capture_output=True, text=True, timeout=60)
    if p.returncode == 101:
        return Raised("panic", (p.stderr or "").strip().splitlines()[-1:] and p.stderr.strip().splitlines()[0])
    if p.returncode != 0:
        try:
            e = json.loads(p.stdout)
            return Raised(e.get("error", "error"), e.get("message", ""))
        except Exception:  # noqa: BLE001
            return Raised("error", p.stderr.strip())
    return json.loads(p.stdout)


# ── comparison ────────────────────────────────────────────────────────────

def _kind(v):
    if v is None:
        return "null"
    if isinstance(v, bool):
        return "bool"
    if isinstance(v, int):
        return "int"
    if isinstance(v, float):
        return "float"
    if isinstance(v, str):
        return "str"
    if isinstance(v, list):
        return "list"
    if isinstance(v, dict):
        return "dict"
    return type(v).__name__


def _str_hint(a: str, b: str) -> str:
    if a.split() == b.split():
        return "whitespace only"
    if a.lower() == b.lower():
        return "case only"
    if a.startswith(b) or b.startswith(a):
        return "one is a prefix of the other"
    if a in b or b in a:
        return "one contains the other"
    return "text differs"


def compare(py, rs, path="$", out=None):
    """Returns [(path, category, detail_redacted, detail_full)]."""
    out = [] if out is None else out
    kp, kr = _kind(py), _kind(rs)
    if kp in ("int", "float") and kr in ("int", "float"):
        if kp != kr:
            if not math.isclose(float(py), float(rs), rel_tol=0, abs_tol=1e-9):
                out.append((path, "value", f"{kp} vs {kr}, values differ", f"{py!r} vs {rs!r}"))
            else:
                out.append((path, "type", f"python {kp} vs rust {kr}", f"{py!r} vs {rs!r}"))
        elif not math.isclose(float(py), float(rs), rel_tol=0, abs_tol=1e-9):
            out.append((path, "value", f"{kp} differs", f"{py!r} vs {rs!r}"))
        return out
    if kp != kr:
        out.append((path, "type", f"python {kp} vs rust {kr}", f"{py!r} vs {rs!r}"))
        return out
    if kp == "dict":
        for k in py:
            if k not in rs:
                out.append((f"{path}.{k}", "missing", "key missing in rust", ""))
            else:
                compare(py[k], rs[k], f"{path}.{k}", out)
        for k in rs:
            if k not in py:
                out.append((f"{path}.{k}", "extra", "extra key in rust", ""))
        pk, rk = [k for k in py if k in rs], [k for k in rs if k in py]
        if pk != rk:
            out.append((path, "order", "key order differs", f"{pk} vs {rk}"))
    elif kp == "list":
        if len(py) != len(rs):
            out.append((path, "length", f"len {len(py)} vs {len(rs)}", ""))
        for i, (a, b) in enumerate(zip(py, rs)):
            compare(a, b, f"{path}[{i}]", out)
    elif py != rs:
        hint = _str_hint(py, rs) if kp == "str" else "differs"
        out.append((path, "value", f"{kp}: {hint}", f"{py!r} vs {rs!r}"))
    return out


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("paths", nargs="*", help="HTML/CSV files or directories")
    ap.add_argument("--py-repo", default=PY_REPO_DEFAULT, help="Checkout of the Python version (tag v1-python); default $WRAPBOOK_PY_REPO or ../wrapbook-cli-py")
    ap.add_argument("--py-tests", help="Python tests dir: use its module-level fixture strings and fixtures/")
    ap.add_argument("--all", action="store_true", help="Run every parser on every input")
    ap.add_argument("--parser", action="append", help="Only these parsers (repeatable)")
    ap.add_argument("--bin", default=str(ROOT / "target" / "debug" / "wrapbook-cli"), help="Rust binary")
    ap.add_argument("--redact", action="store_true", help="Hide values in the diffs (private inputs)")
    ap.add_argument("--max-diffs", type=int, default=15, help="Diff lines shown per case")
    ap.add_argument("--ignore-order", action="store_true", help="Don't report dict key order")
    ap.add_argument("--json", action="store_true", help="Machine-readable results")
    ap.add_argument("--mutate", type=int, default=0, metavar="N",
                    help="Also test up to N variants per HTML input, each with one element removed")
    ap.add_argument("--show-order", action="store_true", help="List order-only differences in the diffs too")
    a = ap.parse_args(argv)
    if not (Path(a.py_repo) / "wrapbook_cli").is_dir():
        ap.error(f"{a.py_repo} is not a Python checkout (no wrapbook_cli/); see the docstring for `git worktree add ... v1-python`")
    sys.path.insert(0, str(Path(a.py_repo).resolve()))

    items = collect(a.paths, a.py_tests)
    if not items:
        ap.error("no inputs")
    if a.mutate:
        items += mutants(items, a.mutate)
    cases = []
    for label, text in items:
        kind = "csv" if label.lower().endswith(".csv") or label.endswith("_CSV") else "html"
        names = list(PARSERS) if a.all else parsers_for(label)
        if a.parser:
            names = [n for n in names if n in a.parser]
        for n in names:
            if a.all and PARSERS[n][1] != kind:
                continue
            cases.append((label, text, n))

    with tempfile.TemporaryDirectory(prefix="wb-parity-") as tmp:
        paths = {}
        for i, (label, text) in enumerate(items):
            p = os.path.join(tmp, f"{i}.{'csv' if label.lower().endswith('.csv') or label.endswith('_CSV') else 'html'}")
            Path(p).write_text(text, encoding="utf-8")
            paths[label] = p
        with ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as pool:
            rust = list(pool.map(lambda c: run_rust(a.bin, c[2], paths[c[0]]), cases))
    results = []
    for (label, text, n), rs in zip(cases, rust):
        py = run_python(n, text)
        if isinstance(py, Raised) or isinstance(rs, Raised):
            if isinstance(py, Raised) and isinstance(rs, Raised):
                status, diffs = ("both-raise" if rs.kind != "panic" else "panic"), []
            else:
                which = "python" if isinstance(py, Raised) else "rust"
                bad = py if which == "python" else rs
                status = "panic" if bad.kind == "panic" else "raise-mismatch"
                diffs = [("$", "raise", f"only {which} raised {bad.kind}", bad.msg)]
        else:
            diffs = compare(py, rs)
            if a.ignore_order:
                diffs = [d for d in diffs if d[1] != "order"]
            cats = {d[1] for d in diffs}
            status = "match" if not diffs else ("type" if cats == {"type"} else "order" if cats == {"order"} else "mismatch")
        results.append({"input": label, "parser": n, "status": status,
                        "diffs": [{"path": d[0], "kind": d[1], "detail": d[2] if a.redact else f"{d[2]}: {d[3]}"}
                                  for d in diffs]})

    if a.json:
        print(json.dumps(results, indent=2))
    else:
        # summary per parser
        statuses = ["match", "both-raise", "order", "type", "mismatch", "raise-mismatch", "panic"]
        by: dict[str, dict[str, int]] = {}
        for r in results:
            by.setdefault(r["parser"], {s: 0 for s in statuses})[r["status"]] += 1
        w = max(len(p) for p in by) if by else 6
        print(f"{'parser':{w}}  " + "  ".join(f"{s:>9}" for s in statuses))
        tot = {s: 0 for s in statuses}
        for p, c in sorted(by.items()):
            print(f"{p:{w}}  " + "  ".join(f"{c[s]:>9}" for s in statuses))
            for s in statuses:
                tot[s] += c[s]
        print(f"{'TOTAL':{w}}  " + "  ".join(f"{tot[s]:>9}" for s in statuses))
        hidden = ("match", "both-raise") + (() if a.show_order else ("order",))
        bad = [r for r in results if r["status"] not in hidden]
        if bad:
            print("\nDiffs:")
        for r in bad:
            print(f"\n[{r['status']}] {r['parser']}  <-  {r['input']}")
            for d in r["diffs"][: a.max_diffs]:
                print(f"    {d['kind']:8} {d['path']}  {d['detail']}")
            if len(r["diffs"]) > a.max_diffs:
                print(f"    ... {len(r['diffs']) - a.max_diffs} more")
    return 0 if all(r["status"] in ("match", "both-raise") for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
