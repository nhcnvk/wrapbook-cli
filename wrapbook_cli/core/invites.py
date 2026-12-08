"""Pending project invites (/u/pending-invites). Accepting is a GET to /invites/<token>/accept."""

from __future__ import annotations

import re

from bs4 import BeautifulSoup

from wrapbook_cli.core.parse import _txt


def parse_invites(html: str) -> list[dict]:
    s = BeautifulSoup(html, "lxml")
    out = []
    for form in s.find_all("form", action=re.compile(r"^/invites/[^/]+/accept$")):
        card = form.find_parent(class_="card-next")
        if card is None:
            continue
        token = form["action"].split("/")[2]
        item = {
            "token": token,
            "company": _txt(card.select_one(".card-next__header h2")),
            "project": _txt(card.select_one(".card-next__header h3")),
            "job_title": _txt(card.select_one("h4")),
            "dates": None, "deal": None, "rate": None, "kit_rate": None,
            "accept_path": form["action"] + "?channel=" + (
                (form.find("input", attrs={"name": "channel"}) or {}).get("value", "in_app")),
        }
        for label in card.select("p.text-body-12-semibold"):
            key = _txt(label).lower()
            vals = []
            sib = label.find_next_sibling("p")
            while sib is not None and "text-body-12-semibold" not in (sib.get("class") or []):
                if _txt(sib):
                    vals.append(_txt(sib))
                sib = sib.find_next_sibling("p")
            if "date" in key:
                item["dates"] = vals[0] if vals else None
            elif "job" in key:
                for v in vals:
                    if v.startswith("Rate:"):
                        item["rate"] = v.split(":", 1)[1].strip()
                    elif v.lower().startswith("kit/box"):
                        item["kit_rate"] = v.split(":", 1)[1].strip()
                    elif item["deal"] is None:
                        item["deal"] = v
        out.append(item)
    return out


def pending(wb) -> list[dict]:
    return parse_invites(wb.get_html("/u/pending-invites"))


def find(invites: list[dict], key: str) -> dict:
    k = key.lower()
    hits = [i for i in invites if i["token"] == key or k in (i["project"] or "").lower() or k in (i["company"] or "").lower()]
    if len(hits) != 1:
        raise ValueError(f"{len(hits)} pending invites match {key!r}; use the token from `invite list`")
    return hits[0]


def accept(wb, invite: dict) -> dict:
    """Open the accept link in a tab (this IS the acceptance) and report where Wrapbook lands."""
    with wb._tab(invite["accept_path"]) as page:
        url = page.url
        text = page.evaluate("() => (document.querySelector('main') || document.body).innerText.slice(0, 1500)")
        m = re.search(r"/u/projects/(\d+)", url)
        return {"accepted": True, "landed_on": url.replace("https://app.wrapbook.com", ""),
                "project_id": int(m.group(1)) if m else None, "page_excerpt": text}
