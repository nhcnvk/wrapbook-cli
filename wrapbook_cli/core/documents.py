"""Tax documents (withholding forms, year-end W-2/1099s) and onboarding status. Read-only."""

from __future__ import annotations

import os
import re

from wrapbook_cli.core import parse


def tax_documents(wb) -> dict:
    return {
        "withholding": parse.parse_withholding_forms(wb.get_html("/u/worker/tax-documents?tab=tax_withholdings")),
        "year_end": parse.parse_year_end_forms(wb.get_html("/u/worker/tax-documents?tab=tax_forms")),
    }


def _safe(name: str) -> str:
    return re.sub(r"[^A-Za-z0-9._-]+", "-", name).strip("-")


def _write_pdf(data: bytes, path: str) -> dict:
    if not data.startswith(b"%PDF-"):
        raise RuntimeError(f"Wrapbook did not return a PDF for {os.path.basename(path)}")
    os.makedirs(os.path.dirname(os.path.abspath(path)) or ".", exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
    return {"path": os.path.abspath(path), "bytes": len(data)}


def download_tax_documents(wb, out_dir: str, year: int | None = None, kind: str = "all",
                           ids: list[int] | None = None) -> list[dict]:
    """Save year-end forms and/or withholding forms as PDFs into out_dir.

    kind: 'year-end', 'withholding' or 'all'. year filters year-end forms. ids picks specific year-end forms.
    """
    docs = tax_documents(wb)
    saved = []
    if kind in ("all", "year-end"):
        for d in docs["year_end"]:
            if year and d["year"] != year:
                continue
            if ids and d["id"] not in ids:
                continue
            name = f"{d['year']}-{_safe(d['form'])}-{d['id']}.pdf"
            res = _write_pdf(wb.get_bytes(d["href"]), os.path.join(out_dir, name))
            saved.append({"type": "year-end", "year": d["year"], "form": d["form"], "id": d["id"], **res})
    if kind == "withholding" or (kind == "all" and not ids and not year):
        for d in docs["withholding"]:
            name = f"withholding-{_safe(d['form'])}.pdf"
            res = _write_pdf(wb.get_bytes(d["download"]), os.path.join(out_dir, name))
            saved.append({"type": "withholding", "form": d["form"], **res})
    return saved


def project_documents(wb, project_id: int) -> dict:
    d = parse.parse_project_documents(wb.get_html(f"/u/projects/{project_id}/documents"))
    d["project_id"] = project_id
    return d


def download_project_documents(wb, project_id: int, out_dir: str) -> list[dict]:
    d = project_documents(wb, project_id)
    saved = []
    for doc in d["startwork"]:
        if not doc["pdf"]:
            continue
        name = f"{project_id}-{_safe(doc['document'])}.pdf"
        saved.append({"document": doc["document"], **_write_pdf(wb.get_bytes(doc["pdf"]), os.path.join(out_dir, name))})
    return saved


def _signed(v: str | None) -> bool:
    return bool(v) and (v.startswith("Signed") or v.startswith("Viewed") or "No signature required" in v)


def onboarding_status(wb, project_id: int | None = None) -> dict:
    """Account-level items plus, per project, the card's onboarding state, I-9 and start paperwork."""
    from wrapbook_cli.core import projects as projects_mod

    profile = parse.parse_worker_profile(wb.get_html("/u/worker"))
    projects_html = wb.get_html("/u/projects")
    flags = parse.parse_onboarding_flags(projects_html)
    names = {p["id"]: p["name"] for p in parse.parse_projects(projects_html)["current"]}
    ids = [project_id] if project_id else list(flags)
    out_projects = []
    for pid in ids:
        docs = project_documents(wb, pid)
        pending = [s["document"] for s in docs["startwork"] if not _signed(s["your_signature"])]
        i9 = docs["i9"]["status"] if docs["i9"] else None
        state = flags.get(pid)
        out_projects.append({
            "project_id": pid, "project": names.get(pid), "onboarding": state,
            "complete": (state or "").lower() == "onboarding complete" and not pending,
            "i9": i9, "startwork": docs["startwork"], "pending_signatures": pending,
            "finish_url": f"https://app.wrapbook.com/u/projects/{pid}/details",
        })
    account_todo = [k for k, v in profile["items"].items() if re.search(r"to be completed|required|missing|not (yet )?added", v or "", re.I)]
    return {"account": profile["items"], "account_todo": account_todo, "projects": out_projects}
