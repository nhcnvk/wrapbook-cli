//! Parsers for Wrapbook's server-rendered worker pages (pure functions, no I/O).
//! Port of wrapbook_cli/core/parse.py.

#![allow(clippy::collapsible_if)]

use crate::html::{self as h, El};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub use crate::html::money;

pub const TIME_FIELDS: [&str; 6] = [
    "localized_start_at", "localized_end_at",
    "localized_meal_1_start_at", "localized_meal_1_end_at",
    "localized_meal_2_start_at", "localized_meal_2_end_at",
];

/// A lazily compiled, cached regex literal.
macro_rules! re {
    ($p:expr) => {{
        static R: LazyLock<Regex> = LazyLock::new(|| Regex::new($p).unwrap());
        &*R
    }};
}

fn fv(x: Option<f64>) -> Value {
    x.map(|v| json!(v)).unwrap_or(Value::Null)
}

fn ov(x: Option<&str>) -> Value {
    x.map(|v| json!(v)).unwrap_or(Value::Null)
}

fn iv(x: Option<i64>) -> Value {
    x.map(|v| json!(v)).unwrap_or(Value::Null)
}

fn cells(tr: El) -> Vec<String> {
    h::tds(tr).into_iter().map(h::txt).collect()
}

fn headers_of(table: El) -> Vec<String> {
    h::find_all(table, &["th"]).into_iter().map(h::txt).collect()
}

// ── /u/projects ──────────────────────────────────────────────────────────

/// `/u/projects` -> {"current": [...], "past": [...]}
pub fn parse_projects(html: &str) -> Value {
    let doc = h::soup(html);
    let mut current: Vec<Value> = vec![];
    for card in h::doc_select(&doc, "div.card-next") {
        let Some(link) = h::find_attr_re(card, "a", "href", re!(r"^/u/projects/\d+/(details|onboard)")) else { continue };
        let mut dates: Option<String> = None;
        let mut deal: Option<String> = None;
        let mut rate: Option<String> = None;
        let mut kit_rate: Option<String> = None;
        let mut flags: Vec<Value> = vec![];
        for badge in h::select(card, ".card-next__header .flex.gap-8 > *") {
            let t = h::txt(badge);
            if !t.is_empty() {
                flags.push(json!(t));
            }
        }
        for label in h::select(card, "p.text-body-12-semibold") {
            let mut values: Vec<String> = vec![];
            let mut sib = h::next_sibling(label, "p");
            while let Some(s) = sib {
                if h::has_class(s, "text-body-12") && !h::has_class(s, "text-body-12-semibold") {
                    let t = h::txt(s);
                    if !t.is_empty() {
                        values.push(t);
                    }
                    sib = h::next_sibling(s, "p");
                } else {
                    break;
                }
            }
            let key = h::txt(label).to_lowercase();
            if key.contains("date") {
                dates = values.first().cloned();
            } else if key.contains("job") {
                for v in values {
                    let after = |v: &str| v.split_once(':').map(|(_, b)| b.trim().to_string()).unwrap_or_default();
                    if v.starts_with("Rate:") {
                        rate = Some(after(&v));
                    } else if v.to_lowercase().starts_with("kit/box") {
                        kit_rate = Some(after(&v));
                    } else if deal.is_none() {
                        deal = Some(v);
                    }
                }
            }
        }
        current.push(json!({
            "id": iv(h::id_from(h::attr_or(link, "href"), "projects")),
            "company": h::txt_opt(h::select_one(card, ".card-next__header h2")),
            "name": h::txt_opt(h::select_one(card, ".card-next__header h3")),
            "job_title": h::txt_opt(h::select_one(card, "h4")),
            "dates": dates,
            "deal": deal,
            "rate": rate,
            "kit_rate": kit_rate,
            "flags": flags,
        }));
    }
    let mut past: Vec<Value> = vec![];
    if let Some(heading) = h::find_string(h::root(&doc), re!(r"Past Projects")) {
        if let Some(table) = h::find_next_from(&doc, heading.id, "table") {
            for tr in h::find_all(table, &["tr"]) {
                let tds = h::tds(tr);
                let a = h::find_attr_re(tr, "a", "href", re!(r"/u/projects/\d+"));
                if let (true, Some(a)) = (tds.len() >= 3, a) {
                    past.push(json!({
                        "id": iv(h::id_from(h::attr_or(a, "href"), "projects")),
                        "name": h::txt(tds[0]),
                        "company": h::txt(tds[1]),
                        "job_title": h::txt(tds[2]),
                    }));
                }
            }
        }
    }
    json!({"current": current, "past": past})
}

// ── /u/projects/<id>/details ─────────────────────────────────────────────

/// `/u/projects/<id>/details` -> {"submissions": [...], "nav": {...}, "title": ...}
pub fn parse_project_details(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let title = h::find(root, &["title"]);
    let mut submissions: Vec<Value> = vec![];
    let mut nav = Map::new();
    for a in h::find_all(root, &["a"]) {
        let Some(href) = h::attr(a, "href") else { continue };
        let t = h::txt(a);
        if t == "Dashboard" || t == "Timecard & allowances" || t == "Documents" {
            nav.insert(t, json!(href));
        }
    }
    for table in h::find_all(root, &["table"]) {
        let (headers, rows) = h::table_rows(table);
        if headers.is_empty() || !headers[0].contains("Week ending") {
            continue;
        }
        for tr in rows {
            let cs = cells(tr);
            let row = h::zip_row(&headers, &cs);
            let link = h::find_attr_re(tr, "a", "href", re!(r"/submissions/\d+"));
            let href = link.map(|l| h::attr_or(l, "href")).unwrap_or("");
            let dh = h::get(&row, "Days Hours").unwrap_or("").replace('\u{a0}', " ");
            let days = re!(r"([\d.]+)\s*days?").captures(&dh).and_then(|m| m[1].parse::<f64>().ok());
            let hours = re!(r"([\d.]+)\s*hrs?").captures(&dh).and_then(|m| m[1].parse::<f64>().ok());
            let dash = |k: &str| match h::get(&row, k) {
                None | Some("") | Some("-") => Value::Null,
                Some(v) => json!(v),
            };
            submissions.push(json!({
                "id": iv(h::id_from(href, "submissions")),
                "week_ending": ov(h::get(&row, "Week ending")),
                "days": fv(days),
                "hours": fv(hours),
                "allowances": dash("Allowances"),
                "gross": fv(money(h::get(&row, "Gross"))),
                "status": ov(h::get(&row, "Timecard status")),
                "payments": dash("Payments"),
                "created": re!(r"\s+").replace_all(h::get(&row, "Created on").unwrap_or(""), " ").to_string(),
                "editable": href.ends_with("/edit"),
            }));
        }
        break;
    }
    json!({
        "submissions": submissions,
        "nav": nav,
        "title": title.map(h::txt),
    })
}

// ── /u/projects/<id>/submissions/<sid> (read view) ───────────────────────

fn clean_time(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() || v == "-" { None } else { Some(v.to_string()) }
}

fn is_sort_label(s: &str) -> bool {
    ["Date", "Type", "Units", "Status", "Payment", "Total amount"].contains(&s) || s.ends_with("(ascending)")
}

/// A day's gross from its summary slot. Drafts show the recognized hours there ("10"), not money,
/// so text without a `$` is no gross.
fn day_gross(text: &str) -> Option<f64> {
    if text.contains('$') { money(Some(text)) } else { None }
}

/// Timecard read view.
pub fn parse_timecard(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let mut days: Vec<Value> = vec![];
    for blk in h::doc_select(&doc, "div.timecard-summary") {
        let shift_id = re!(r"(\d+)$").captures(h::attr_or(blk, "id")).and_then(|m| m[1].parse::<i64>().ok());
        let mut times = Map::new();
        for tr in h::select(blk, "table.table-timecard-details tr") {
            let label = h::txt_opt(h::find(tr, &["th"]));
            let td_text = h::txt_opt(h::find(tr, &["td"]));
            if label.starts_with("Meal") {
                let mut ends: Vec<Option<String>> = re!(r"\s+[–-]\s+").splitn(&td_text, 2).map(clean_time).collect();
                ends.resize(2, None);
                ends.truncate(2);
                if ends.iter().any(Option::is_some) {
                    times.insert(label, json!(ends));
                } else {
                    times.insert(label, Value::Null);
                }
            } else {
                times.insert(label, clean_time(&td_text).map(Value::from).unwrap_or(Value::Null));
            }
        }
        let mut items = Map::new();
        for item in h::select(blk, ".timecard-summary__item") {
            let k = h::txt_opt(h::select_one(item, ".timecard-summary__item-title"));
            let v = re!(r"\s*•\s*")
                .replace_all(&h::txt_opt(h::select_one(item, ".timecard-summary__item-data")), " • ")
                .to_string();
            items.insert(k, json!(v));
        }
        days.push(json!({
            "shift_id": iv(shift_id),
            "day": h::txt_opt(h::select_one(blk, ".timecard-summary__title")),
            "gross": fv(day_gross(&h::txt_opt(h::select_one(blk, ".timecard-summary__gross-wages-amt")))),
            "times": times,
            "items": items,
        }));
    }

    let labelled = |label: &str| -> Option<String> {
        let pat = h::re(&format!(r"^\s*{}\s*$", regex::escape(label)));
        let el = h::find_string(root, &pat)?;
        let nxt = h::find_next_string(&doc, el.id, |t| {
            let t = t.trim();
            !t.is_empty() && t != label
        })?;
        Some(h::squash(nxt))
    };

    let mut allowances: Vec<Value> = vec![];
    for table in h::find_all(root, &["table"]) {
        let (headers, rows) = h::table_rows(table);
        if headers.len() < 2 || headers[0] != "Date" || headers[1] != "Type" {
            continue;
        }
        for tr in rows {
            let cs = cells(tr);
            let row = h::zip_row(&headers, &cs);
            let a = h::find_attr_re(tr, "a", "href", re!(r"/u/projects/\d+/[a-z-]+/\d+"));
            allowances.push(json!({
                "date": ov(h::get(&row, "Date")), "type": ov(h::get(&row, "Type")),
                "units": ov(h::get(&row, "Units")), "status": ov(h::get(&row, "Status")),
                "payment": ov(h::get(&row, "Payment")), "total": fv(money(h::get(&row, "Total amount"))),
                "href": a.map(|a| h::attr_or(a, "href")),
            }));
        }
    }
    let mut week: Option<String> = None;
    let mut badge: Option<String> = None;
    let selector = h::find_by(root, |e| h::attr(e, "data-tracking-id") == Some("timecard.worker-week-selector"));
    if let Some(sel) = selector {
        badge = Some(h::txt_opt(h::select_one(sel, ".badge")));
        week = re!(r"[A-Z][a-z]{2} \d{2}, \d{4}").find(&h::txt(sel)).map(|m| m.as_str().to_string());
    }
    if week.is_none() {
        // older markup: first week link in the dropdown
        for a in h::find_all(root, &["a"]) {
            if !h::attr(a, "href").is_some_and(|v| re!(r"/submissions/\d+$").is_match(v)) {
                continue;
            }
            if let Some(m) = re!(r"^[A-Z][a-z]{2} \d{2}, \d{4}").find(&h::txt(a)) {
                week = Some(m.as_str().to_string());
                break;
            }
        }
    }
    let status_l = labelled("Status");
    let status = match badge.filter(|b| !b.is_empty()) {
        Some(b) => Some(b),
        None => match status_l {
            Some(s) if is_sort_label(&s) => None,
            other => other,
        },
    };
    let payment = labelled("Payment").filter(|p| !is_sort_label(p));
    let notice = h::find_string(root, re!(r"W-9 form required")).is_some();
    json!({
        "week_ending": week,
        "deal": labelled("Deal summary"),
        "gross": fv(money(labelled("Gross wages").as_deref())),
        "status": status,
        "payment": payment,
        "days": days,
        "allowances": allowances,
        "notices": if notice { vec!["W-9 form required for kit rentals"] } else { vec![] },
    })
}

// ── /u/projects/<id>/submissions/<sid>/edit (draft form) ─────────────────

/// First non-empty value of `key` in a URL query (Python `parse_qs(...).get(key, [None])[0]`).
fn qs_first(query: &str, key: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, v)| k == key && !v.is_empty())
        .map(|(_, v)| v.into_owned())
}

/// Draft timecard edit form.
pub fn parse_timecard_form(html: &str) -> Value {
    let doc = h::parse(html);
    let root = h::root(&doc);
    let Some(form) = h::find_attr_re(root, "form", "id", re!(r"^form_payables_submission_\d+")) else {
        return json!({"editable": false, "shifts": [], "allowance_types": []});
    };
    let mut shifts: BTreeMap<i64, Map<String, Value>> = BTreeMap::new();
    for inp in h::find_all(form, &["input", "select"]) {
        let Some(name) = h::attr(inp, "name") else { continue };
        if !re!(r"^payables_submission\[shifts_attributes\]").is_match(name) {
            continue;
        }
        let Some(m) = re!(r"^payables_submission\[shifts_attributes\]\[(\d+)\]\[(.+)\]$").captures(name) else { continue };
        let Ok(idx) = m[1].parse::<i64>() else { continue };
        let mut key = m[2].to_string();
        let sh = shifts.entry(idx).or_insert_with(|| {
            let mut mm = Map::new();
            mm.insert("index".into(), json!(idx));
            mm
        });
        if h::tag(inp) == "select" {
            let opt = h::find_by(inp, |o| h::tag(o) == "option" && h::has_attr(o, "selected"))
                .or_else(|| h::find(inp, &["option"]));
            sh.insert(key.clone(), opt.map(|o| ov(h::attr(o, "value"))).unwrap_or(Value::Null));
            let options: Vec<Value> = h::find_all(inp, &["option"])
                .into_iter()
                .map(|o| json!([ov(h::attr(o, "value")), h::txt(o)]))
                .collect();
            sh.insert(format!("{key}_options"), json!(options));
        } else {
            key = key.replace("detail_attributes][", "");
            sh.insert(key, json!(h::attr_or(inp, "value")));
        }
    }
    let mut types: Vec<Value> = vec![];
    let sel = h::find_by(form, |e| h::tag(e) == "select" && h::attr(e, "name") == Some("payables_submission[value]"));
    if let Some(sel) = sel {
        let base = url::Url::parse("http://h/").unwrap();
        for o in h::find_all(sel, &["option"]) {
            let v = h::attr_or(o, "value");
            if v.is_empty() {
                continue;
            }
            let parsed = url::Url::options().base_url(Some(&base)).parse(v);
            let (path, query) = match &parsed {
                Ok(u) => (u.path().to_string(), u.query().unwrap_or("").to_string()),
                Err(_) => (v.split(['?', '#']).next().unwrap_or("").to_string(), String::new()),
            };
            let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
            let kind = if parts.len() >= 2 { parts[parts.len() - 2] } else { "" };
            types.push(json!({
                "label": h::txt(o), "kind": kind, "url": v,
                "taxable": qs_first(&query, "taxable"),
                "week_start": qs_first(&query, "start_date"),
            }));
        }
    }
    // The timecard's own day rows are the truth. The allowance links' start_date can be stale
    // (seen live on a declined timecard: links said one week, the days were three weeks later).
    // Python took it from the links only; we fall back to them when there are no day rows.
    let first_day = shifts
        .values()
        .filter_map(|s| s.get("date").and_then(Value::as_str))
        .filter(|d| re!(r"^\d{4}-\d{2}-\d{2}$").is_match(d))
        .min()
        .map(str::to_string);
    let week_start = first_day.or_else(|| types.iter().find_map(|t| t["week_start"].as_str().map(str::to_string)));
    json!({
        "editable": true,
        "form_id": ov(h::attr(form, "id")),
        "action": ov(h::attr(form, "action")),
        "week_start": week_start,
        "shifts": shifts.into_values().map(Value::Object).collect::<Vec<_>>(),
        "allowance_types": types,
    })
}

// ── modal: /u/projects/<id>/submissions/new ──────────────────────────────

/// "New timecard" modal -> [{"start_date", "week_ending"}]
pub fn parse_new_timecard_options(html: &str) -> Value {
    let doc = h::parse(html);
    let Some(sel) = h::find_by(h::root(&doc), |e| h::tag(e) == "select" && h::attr(e, "name") == Some("start_date")) else {
        return json!([]);
    };
    let out: Vec<Value> = h::find_all(sel, &["option"])
        .into_iter()
        .filter(|o| !h::attr_or(*o, "value").is_empty())
        .map(|o| json!({"start_date": ov(h::attr(o, "value")), "week_ending": h::txt(o)}))
        .collect();
    json!(out)
}

// ── modal: /u/projects/<id>/kit-rentals/<kid> ────────────────────────────

/// Kit rental view modal.
pub fn parse_kit_rental(html: &str) -> Value {
    let doc = h::soup(html);
    let lines = h::lines(h::root(&doc));
    let labels = ["Date of expense", "Daily amount", "Work location", "List kit items", "Status", "Payment", "Total amount"];
    let mut out: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(label) = labels.iter().find(|x| **x == l.as_str()) {
            let mut vals = vec![];
            let mut j = i + 1;
            while j < lines.len() && !labels.contains(&lines[j].as_str()) {
                vals.push(lines[j].clone());
                j += 1;
            }
            out.insert(*label, vals);
        }
    }
    let empty: Vec<String> = vec![];
    let first = |k: &str| out.get(k).and_then(|v| v.first()).cloned();
    let daily = out.get("Daily amount").unwrap_or(&empty);
    let items = out.get("List kit items").unwrap_or(&empty).join("\n");
    json!({
        "date": daily.first(),
        "daily_amount": fv(daily.get(1).and_then(|d| money(Some(d)))),
        "work_location": first("Work location"),
        "items": if items.is_empty() { Value::Null } else { json!(items) },
        "status": first("Status"),
        "payment": first("Payment"),
        "total": fv(first("Total amount").and_then(|t| money(Some(&t)))),
    })
}

// ── payments tables ─────────────────────────────────────────────────────

/// Payments tables -> [ {...} ]
pub fn parse_payments(html: &str) -> Value {
    let doc = h::soup(html);
    let mut out: Vec<Value> = vec![];
    for table in h::find_all(h::root(&doc), &["table"]) {
        let (headers, rows) = h::table_rows(table);
        if !headers.iter().any(|x| x == "Net pay") {
            continue;
        }
        for tr in rows {
            let cs = cells(tr);
            let row = h::zip_row(&headers, &cs);
            let stub = h::find_attr_re(tr, "a", "href", re!(r"/paystub$"));
            let pdf = h::find_attr_re(tr, "a", "href", re!(r"/paystub\.pdf$"));
            let id_href = match (stub, pdf) {
                (Some(s), _) => h::attr_or(s, "href"),
                (None, Some(p)) => h::attr_or(p, "href"),
                _ => "",
            };
            let issued = match h::get(&row, "Issued at") {
                Some(s) if !s.is_empty() => Some(s),
                _ => h::get(&row, "Issued on"),
            };
            out.push(json!({
                "id": iv(h::id_from(id_href, "worker_payments")),
                "status": ov(h::get(&row, "Status")),
                "entity": ov(h::get(&row, "Production Entity")),
                "project": ov(h::get(&row, "Project")),
                "items": ov(h::get(&row, "Items")),
                "issued": ov(issued),
                "net_pay": fv(money(h::get(&row, "Net pay"))),
                "paystub": stub.map(|s| h::attr_or(s, "href")),
                "paystub_pdf": pdf.map(|p| h::attr_or(p, "href")),
            }));
        }
    }
    json!(out)
}

pub fn next_page_link(html: &str) -> Option<String> {
    let doc = h::parse(html);
    let root = h::root(&doc);
    let rel_next = h::find_by(root, |e| {
        h::tag(e) == "a" && h::attr(e, "rel").is_some_and(|r| r.split_whitespace().any(|x| x == "next"))
    });
    let a = rel_next.or_else(|| {
        h::find_by(root, |e| {
            h::tag(e) == "a" && h::attr(e, "aria-label").is_some_and(|v| v.to_lowercase().contains("next"))
        })
    })?;
    match h::attr(a, "href") {
        Some(href) if !href.is_empty() && href != "#" => Some(href.to_string()),
        _ => None,
    }
}

// ── /u/worker/tax-documents ──────────────────────────────────────────────

/// Tax withholdings tab: W-4, state forms (e.g. CA DE 4), W-9, with download/edit links.
pub fn parse_withholding_forms(html: &str) -> Value {
    let doc = h::soup(html);
    let mut out: Vec<Value> = vec![];
    for tr in h::find_all(h::root(&doc), &["tr"]) {
        let tds = h::tds(tr);
        // dict semantics: later duplicates replace the value, keeping the first position
        let mut links: Vec<(String, String)> = vec![];
        for a in h::find_all(tr, &["a"]) {
            let Some(href) = h::attr(a, "href") else { continue };
            let key = h::txt(a).to_lowercase();
            match links.iter_mut().find(|(k, _)| *k == key) {
                Some(slot) => slot.1 = href.to_string(),
                None => links.push((key, href.to_string())),
            }
        }
        let dl = links.iter().find(|(t, _)| t.starts_with("download")).map(|(_, hr)| hr.clone());
        let (false, Some(dl)) = (tds.is_empty(), dl) else { continue };
        let get = |k: &str| links.iter().find(|(t, _)| t == k).map(|(_, hr)| hr.clone());
        out.push(json!({"form": h::txt(tds[0]), "download": dl, "edit": get("edit"), "view": get("view")}));
    }
    json!(out)
}

/// End-of-year tab: W-2, 1099-MISC/NEC, EITC notices, each viewable as a PDF.
pub fn parse_year_end_forms(html: &str) -> Value {
    let doc = h::soup(html);
    let mut out: Vec<Value> = vec![];
    for a in h::find_all_attr_re(h::root(&doc), "a", "href", re!(r"^/u/worker/tax-documents/\d+$")) {
        let href = h::attr_or(a, "href");
        let name = match h::parent_tag(a, "tr") {
            Some(tr) => h::txt_opt(h::find(tr, &["td"])),
            None => h::txt(a),
        };
        let name = re!(r"\s*\(Worker Copy\)\s*").replace_all(&name, "").trim().to_string();
        let m = re!(r"^(\d{4})\s+(.*)").captures(&name);
        out.push(json!({
            "id": iv(h::id_from(href, "tax-documents")),
            "year": m.as_ref().and_then(|m| m[1].parse::<i64>().ok()),
            "form": m.as_ref().map(|m| m[2].to_string()).unwrap_or(name.clone()),
            "copy": "Worker Copy",
            "href": href,
        }));
    }
    json!(out)
}

// ── /u/projects/<id>/documents and /u/worker (onboarding) ───────────────

pub fn parse_project_documents(html: &str) -> Value {
    let doc = h::soup(html);
    let mut i9 = Value::Null;
    let mut startwork: Vec<Value> = vec![];
    let mut shared: Vec<Value> = vec![];
    for table in h::find_all(h::root(&doc), &["table"]) {
        let (headers, rows) = h::table_rows(table);
        let first = headers.first().map(String::as_str);
        for tr in rows {
            let cs = cells(tr);
            let links: Vec<String> = h::find_all(tr, &["a"])
                .into_iter()
                .filter_map(|a| h::attr(a, "href"))
                .map(str::to_string)
                .collect();
            let row = h::zip_row(&headers, &cs);
            if first == Some("Startwork") {
                let pdf = links.iter().find(|l| l.ends_with(".pdf")).cloned();
                let id = pdf
                    .as_deref()
                    .and_then(|p| re!(r"/startwork/(\d+)").captures(p))
                    .and_then(|m| m[1].parse::<i64>().ok());
                startwork.push(json!({
                    "document": cs[0], "your_signature": ov(h::get(&row, "Your signature")),
                    "company_signature": ov(h::get(&row, "Company signature")), "pdf": pdf,
                    "id": iv(id),
                }));
            } else if first == Some("Document") && !cs.is_empty() && cs[0].contains("I-9") {
                i9 = json!({"status": ov(h::get(&row, "Description")), "href": links.first()});
            } else if first == Some("Document name") {
                shared.push(json!({"name": cs[0], "description": ov(h::get(&row, "Description")),
                                   "created": ov(h::get(&row, "Created on")), "links": links}));
            }
        }
    }
    json!({"i9": i9, "startwork": startwork, "shared": shared})
}

/// Project id (as a string key, like JSON) -> onboarding tooltip or null.
pub fn parse_onboarding_flags(html: &str) -> Value {
    let doc = h::parse(html);
    let mut out = Map::new();
    for card in h::doc_select(&doc, "div.card-next") {
        let Some(link) = h::find_attr_re(card, "a", "href", re!(r"^/u/projects/\d+/(details|onboard)")) else { continue };
        let tip = h::select_one(card, ".card-next__body [data-tippy-content]");
        let key = h::id_from(h::attr_or(link, "href"), "projects").map(|i| i.to_string()).unwrap_or_else(|| "null".into());
        out.insert(key, tip.map(|t| ov(h::attr(t, "data-tippy-content"))).unwrap_or(Value::Null));
    }
    Value::Object(out)
}

/// Ids of the projects whose card on `/u/projects` links `/u/projects/<id>/onboard` (an open onboarding wizard).
pub fn parse_onboard_links(html: &str) -> Vec<i64> {
    let doc = h::parse(html);
    let mut out: Vec<i64> = vec![];
    for card in h::doc_select(&doc, "div.card-next") {
        for a in h::find_all_attr_re(card, "a", "href", re!(r"^/u/projects/\d+/onboard")) {
            if let Some(id) = h::id_from(h::attr_or(a, "href"), "projects") {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    out
}

/// `/u/worker` -> {"items": {...}, "ssn_on_file": bool}
pub fn parse_worker_profile(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let mut items = Map::new();
    for table in h::find_all(root, &["table"]) {
        let headers = headers_of(table);
        let rows: Vec<El> = h::find_all(table, &["tr"]).into_iter().filter(|tr| h::find(*tr, &["td"]).is_some()).collect();
        let hs: &[String] = if headers.len() > 1 && rows.len() == headers.len() - 1 && headers[0] == "Loan-Out Info" {
            // Wrapbook renders the first item outside the table body; the rest line up 1:1.
            &headers[1..]
        } else {
            &headers[..]
        };
        for (hd, tr) in hs.iter().zip(rows) {
            items.insert(hd.clone(), json!(h::txt_opt(h::find(tr, &["td"]))));
        }
    }
    let text = h::lines(root).join("\n");
    if !items.contains_key("Loan-Out Info") {
        let headers: Vec<String> = h::find_all(root, &["th"]).into_iter().map(h::txt).collect();
        for m in re!(r"Loan-Out Info\n(.+)").captures_iter(&text) {
            if !headers.iter().any(|x| x == &m[1]) {
                items.insert("Loan-Out Info".into(), json!(m[1].to_string()));
                break;
            }
        }
    }
    json!({"items": items, "ssn_on_file": text.contains("SSN:")})
}
