"""Projects, workweeks and timecards: reads against the live Wrapbook app."""

from __future__ import annotations

from wrapbook_cli.core import parse


def list_projects(wb, include_past: bool = False) -> dict:
    data = parse.parse_projects(wb.get_html("/u/projects"))
    if not include_past:
        data.pop("past", None)
    return data


def project_details(wb, project_id: int) -> dict:
    html = wb.get_html(f"/u/projects/{project_id}/details")
    d = parse.parse_project_details(html)
    d["project_id"] = project_id
    return d


def open_weeks(wb, project_id: int) -> list[dict]:
    """Workweeks Wrapbook will let you start a new timecard for."""
    return parse.parse_new_timecard_options(wb.get_html(f"/u/projects/{project_id}/submissions/new", frame="modal_frame"))


def timecard(wb, project_id: int, submission_id: int) -> dict:
    tc = parse.parse_timecard(wb.get_html(f"/u/projects/{project_id}/submissions/{submission_id}"))
    tc.update({"project_id": project_id, "submission_id": submission_id})
    return tc


def timecard_form(wb, project_id: int, submission_id: int) -> dict:
    return parse.parse_timecard_form(wb.get_html(f"/u/projects/{project_id}/submissions/{submission_id}/edit"))


def kit_rental(wb, project_id: int, kit_id: int) -> dict:
    d = parse.parse_kit_rental(wb.get_html(f"/u/projects/{project_id}/kit-rentals/{kit_id}", frame="modal_frame"))
    d.update({"project_id": project_id, "kit_id": kit_id})
    return d
