//! Account settings, paid sick leave, timecard notes and project contacts.
//! Port of wrapbook_cli/core/account.py.
//!
//! Profile, tax, bank and notification settings are read-only here. PII is masked
//! before it leaves this module: SSN and bank account show the last 4 digits only,
//! phone shows the last 4, the street address is reduced to its state, and date of
//! birth is dropped.
//!
//! The only writes are two dry-run-by-default form fills: a paid sick time request
//! and a timecard note. They read back FormData and click Wrapbook's own submit
//! button only when apply=true.

use crate::backend::{Wrapbook, num};
use crate::core::parse;
use crate::err;
use crate::error::Result;
use crate::html::{self as h, El};
use serde_json::{Map, Value, json};
use std::time::Duration;

const KIND: &str = "AccountError";

// ── small helpers ────────────────────────────────────────────────────────

fn nz(s: String) -> Value {
    if s.is_empty() { Value::Null } else { Value::String(s) }
}

fn t(e: Option<El<'_>>) -> String {
    h::txt_opt(e)
}

fn parent_el(e: El<'_>) -> Option<El<'_>> {
    e.parent().and_then(El::wrap)
}

/// `dict(zip(headers, cells))`: later duplicates overwrite the value but keep the first position.
fn zip_dict(headers: &[String], cells: &[String]) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in headers.iter().zip(cells.iter()) {
        m.insert(k.clone(), json!(v));
    }
    m
}

fn last_chars(s: &str, n: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    c[c.len().saturating_sub(n)..].iter().collect()
}

/// Python `repr(str)`.
pub fn pyrepr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(q);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Python `repr()` of a JSON-ish value (dict/list/str/None/True/False/numbers).
pub fn pyrepr(v: &Value) -> String {
    match v {
        Value::String(s) => pyrepr_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(pyrepr).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", pyrepr_str(k), pyrepr(v))).collect::<Vec<_>>().join(", ")
        ),
        other => crate::ctx::pystr(other),
    }
}

// ── masking ──────────────────────────────────────────────────────────────

/// Last 4 digits of whatever digits s holds ('***-**-1234' -> '1234').
pub fn last4(s: Option<&str>) -> Option<String> {
    let digits: String = s.unwrap_or("").chars().filter(|c| c.is_numeric()).collect();
    if digits.chars().count() >= 4 { Some(last_chars(&digits, 4)) } else { None }
}

pub fn mask_ssn(s: Option<&str>) -> Option<String> {
    last4(s).map(|l| format!("***-**-{l}"))
}

/// Cut every run of 5+ digits (or masked digits like ****1234) down to ****NNNN.
pub fn mask_digits(text: Option<&str>) -> Option<String> {
    let text = text?;
    let r = h::re(r"[*•xX#\d][*•xX#\d-]{3,}\d{4}\b|\d{5,}");
    Some(r.replace_all(text, |c: &regex::Captures| format!("****{}", last_chars(&c[0], 4))).into_owned())
}

fn state_of(address: &str) -> Option<String> {
    h::re(r",\s*([A-Z]{2})\s+\d{5}").captures(address).map(|c| c[1].to_string())
}

fn hours(s: &str) -> Option<f64> {
    let m = h::re(r"(-?[\d,]*\.?\d+)\s*hrs?").captures(s)?;
    m[1].replace(',', "").parse().ok()
}

fn opt_f(v: Option<f64>) -> Value {
    v.map(|x| json!(x)).unwrap_or(Value::Null)
}

// ── /u/worker + /user: account profile ───────────────────────────────────

fn edit_link_key(label: &str) -> Option<&'static str> {
    Some(match label {
        "Edit personal tax information" => "personal_tax_info",
        "Payment Method" => "payment_method",
        "Loan-Out Info" => "loan_out",
        "Demographic Questionnaire" => "demographics",
        "End of Year Tax Forms" => "year_end_delivery",
        "Paid Sick Leave" => "paid_sick_leave",
        _ => return None,
    })
}

/// The /u/worker profile card, masked. DOB is never returned.
pub fn parse_worker_header(html: &str) -> Value {
    let doc = h::soup(html);
    let info = h::doc_select_one(&doc, ".worker-details").unwrap_or(h::root(&doc));
    let name = h::doc_select_one(&doc, ".profile__name");
    let email = h::select_one(info, "p.email");
    let phone = h::select_one(info, "p.phone");
    let address = h::select_one(info, "p.address");
    let ssn = h::select_one(info, "p.ssn");
    let dob = h::select_one(info, "p.dob");
    json!({
        "name": nz(t(name)),
        "email": nz(t(email)),
        "phone_last4": phone.and_then(|p| last4(Some(&h::txt(p)))),
        "address_on_file": address.is_some_and(|a| !h::txt(a).is_empty()),
        "address_state": address.and_then(|a| state_of(&h::txt(a))),
        "ssn": ssn.and_then(|s| mask_ssn(Some(&h::txt(s)))),
        "dob_on_file": dob.is_some_and(|d| !h::txt(d).is_empty()),
    })
}

/// Edit/view routes on /u/worker, keyed by section (for pointing the user at the right page).
pub fn parse_worker_links(html: &str) -> Value {
    let doc = h::soup(html);
    let mut out = Map::new();
    let strip = h::re(r"^https://app\.wrapbook\.com");
    for a in h::doc_select(&doc, "a[href]") {
        let href = h::attr_or(a, "href");
        if let Some(k) = edit_link_key(&h::txt(a)) {
            out.insert(k.into(), json!(href));
            continue;
        }
        let th = h::parent_tag(a, "tr").and_then(|tr| h::find(tr, &["th"]));
        if let Some(k) = th.and_then(|th| edit_link_key(&h::txt(th))) {
            out.insert(k.into(), json!(strip.replace(href, "").into_owned()));
        }
    }
    Value::Object(out)
}

/// /user: login-level settings (emails, MFA, saved signature). Phone is masked.
pub fn parse_user_settings(html: &str) -> Value {
    let doc = h::soup(html);
    let mut rows: std::collections::HashMap<String, El> = std::collections::HashMap::new();
    for tr in h::doc_select(&doc, "tr") {
        if let Some(th) = h::find(tr, &["th"]) {
            rows.insert(h::txt(th), tr);
        }
    }
    let mut emails = Vec::new();
    if let Some(row) = rows.get("Emails") {
        for span in h::select(*row, "span.pii") {
            let stack = parent_el(span);
            emails.push(json!({"email": h::txt(span), "primary": stack.is_some_and(|s| h::txt(s).contains("Primary"))}));
        }
    }
    let sig_text = rows.get("Saved signature").and_then(|r| h::find(*r, &["td"])).map(h::txt).unwrap_or_default();
    let roles_td = rows.get("Role(s)").and_then(|r| h::find(*r, &["td"]));
    let td_of = |label: &str| rows.get(label).map(|r| t(h::find(*r, &["td"])));
    json!({
        "name": td_of("Name"),
        "roles": roles_td.map(h::txt).filter(|s| !s.is_empty()),
        "emails": emails,
        "phone_last4": td_of("Phone").and_then(|p| last4(Some(&p))),
        "mfa_settings": rows.contains_key("Multi-factor authentication").then_some("/user/mfa_auth0s"),
        "saved_signature": if sig_text.starts_with("Saved") { sig_text.split(" Remove").next().map(str::to_string) } else { None },
    })
}

/// parse_worker_profile items with account numbers cut to the last 4.
pub fn masked_profile_items(items: &Value) -> Value {
    let mut out = Map::new();
    if let Some(m) = items.as_object() {
        for (k, v) in m {
            out.insert(k.clone(), mask_digits(v.as_str()).map(Value::String).unwrap_or(Value::Null));
        }
    }
    Value::Object(out)
}

pub fn account_profile(wb: &mut Wrapbook) -> Result<Value> {
    let worker_html = wb.get_html("/u/worker", None)?;
    let prof = parse::parse_worker_profile(&worker_html);
    let worker = parse_worker_header(&worker_html);
    let items = masked_profile_items(&prof["items"]);
    let links = parse_worker_links(&worker_html);
    let user = parse_user_settings(&wb.get_html("/user", None)?);
    Ok(json!({"worker": worker, "items": items, "links": links, "user": user}))
}

// ── /user/subscriptions: notification settings (read only) ───────────────

pub fn parse_notification_settings(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let form = h::find_attr_re(root, "form", "action", &h::re(r"^/user/subscriptions$")).unwrap_or(root);
    let mut groups = h::select(form, ".form-group--switches");
    if groups.is_empty() {
        groups = vec![form];
    }
    let key_re = h::re(r"\[(.+)\]");
    let mut out = Vec::new();
    for group in groups {
        let gname = h::select_one(group, ".form-group__header").map(h::txt);
        for b in h::select(group, r#"input[type=checkbox][name^="subscriptions_form["]"#) {
            let key = key_re.captures(h::attr_or(b, "name")).map(|c| c[1].to_string()).unwrap_or_default();
            let id = h::attr_or(b, "id");
            let label = if id.is_empty() {
                None
            } else {
                h::find_by(form, |e| h::tag(e) == "label" && h::attr(e, "for") == Some(id))
            };
            let lt = t(label);
            out.push(json!({"group": gname, "key": key.clone(), "label": if lt.is_empty() { key } else { lt },
                            "enabled": h::has_attr(b, "checked")}));
        }
    }
    Value::Array(out)
}

pub fn notification_settings(wb: &mut Wrapbook) -> Result<Value> {
    Ok(parse_notification_settings(&wb.get_html("/user/subscriptions", None)?))
}

// ── /u/files/uploads: files shared with Support ──────────────────────────

/// Tabs 'Requests' and 'Shared Files'. Each tab: rows of any table, or file links, or empty.
pub fn parse_support_files(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let nonword = h::re(r"\W+");
    let mut out = Map::new();
    for tab in h::select(root, "[role=tab]") {
        let name = h::txt(tab);
        let lower = name.to_lowercase();
        let key = nonword.replace_all(&lower, "_").trim_matches('_').to_string();
        let controls = h::attr_or(tab, "aria-controls");
        let panel = if controls.is_empty() { None } else { h::find_by(root, |e| h::attr(e, "id") == Some(controls)) };
        let mut items: Vec<Value> = Vec::new();
        let mut empty = Value::Null;
        if let Some(panel) = panel {
            for table in h::find_all(panel, &["table"]) {
                let headers: Vec<String> = h::find_all(table, &["th"]).into_iter().map(h::txt).collect();
                for tr in h::find_all(table, &["tr"]) {
                    let tds = h::tds(tr);
                    if tds.is_empty() {
                        continue;
                    }
                    let mut row = if headers.is_empty() {
                        let mut m = Map::new();
                        m.insert("text".into(), json!(h::txt(tr)));
                        m
                    } else {
                        zip_dict(&headers, &tds.iter().map(|td| h::txt(*td)).collect::<Vec<_>>())
                    };
                    if let Some(link) = h::select_one(tr, "a[href]") {
                        row.insert("href".into(), json!(h::attr_or(link, "href")));
                    }
                    items.push(Value::Object(row));
                }
            }
            if items.is_empty() {
                for a in h::select(panel, "a[href]") {
                    items.push(json!({"name": h::txt(a), "href": h::attr_or(a, "href")}));
                }
            }
            if items.is_empty() {
                empty = nz(h::txt(panel));
            }
        }
        out.insert(key, json!({"label": name, "items": items, "empty_message": empty}));
    }
    Value::Object(out)
}

pub fn support_files(wb: &mut Wrapbook) -> Result<Value> {
    Ok(parse_support_files(&wb.get_html("/u/files/uploads", None)?))
}

// ── /u/worker/paid-time-off: paid sick leave ─────────────────────────────

fn metric_key(label: &str) -> Option<&'static str> {
    Some(match label {
        "Accrued YTD" => "accrued_ytd",
        "Total Available" => "total_available",
        "Pending" => "pending",
        "Used YTD" => "used_ytd",
        _ => return None,
    })
}

/// Paid Sick Time Overview.
///
/// companies: one entry per active employer with balances, and per eligible project its
/// request link and request history. inactive_companies: the collapsed 'Inactive Companies'
/// list (total accrued/used per company and per project).
pub fn parse_sick_leave(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::doc_select_one(&doc, ".main-content__inner").unwrap_or(h::root(&doc));
    let mut inactive_box: Option<El> = None;
    let inactive_re = h::re(r"^Inactive Companies");
    for summ in h::find_all(root, &["summary"]) {
        if inactive_re.is_match(&h::txt(summ)) {
            inactive_box = h::parent_tag(summ, "details");
            break;
        }
    }
    let mut companies: Vec<Map<String, Value>> = Vec::new();
    for el in h::find_all(root, &["h4", "div", "details"]) {
        if let Some(b) = inactive_box
            && (el.id() == b.id() || el.ancestors().any(|a| a.id() == b.id()))
        {
            continue;
        }
        if h::tag(el) == "h4" {
            let mut m = Map::new();
            m.insert("company".into(), json!(h::txt(el)));
            for k in ["accrued_ytd", "total_available", "pending", "used_ytd"] {
                m.insert(k.into(), Value::Null);
            }
            m.insert("projects".into(), json!([]));
            m.insert("message".into(), Value::Null);
            companies.push(m);
            continue;
        }
        let Some(cur) = companies.last_mut() else { continue };
        let is_div = h::tag(el) == "div";
        if is_div && h::has_class(el, "metric-block") {
            let label = t(h::select_one(el, ".metric-block__label"));
            if let Some(k) = metric_key(&label) {
                cur.insert(k.into(), opt_f(hours(&t(h::select_one(el, ".metric-block__metric")))));
            }
        } else if is_div && h::has_class(el, "card-empty-state") && h::parent_tag(el, "details").is_none() {
            let msg = t(h::select_one(el, ".card-empty-state__message"));
            cur.insert("message".into(), json!(if msg.is_empty() { h::txt(el) } else { msg }));
        } else if h::tag(el) == "details"
            && let Some(Value::Array(p)) = cur.get_mut("projects")
        {
            p.push(parse_pto_project(el));
        }
    }
    json!({"companies": companies.into_iter().map(Value::Object).collect::<Vec<_>>(),
           "inactive_companies": parse_inactive(inactive_box)})
}

fn accrued_used(text: &str) -> (Option<f64>, Option<f64>) {
    let a = h::re(r"Total Accrued:\s*([\d.]+)\s*hrs?").captures(text).and_then(|c| c[1].parse().ok());
    let u = h::re(r"Used:\s*([\d.]+)\s*hrs?").captures(text).and_then(|c| c[1].parse().ok());
    (a, u)
}

fn parse_inactive(boxel: Option<El<'_>>) -> Vec<Value> {
    let Some(boxel) = boxel else { return vec![] };
    let mut out = Vec::new();
    for det in h::select(boxel, ".accordion__content > details") {
        let summ = h::find(det, &["summary"]);
        let ps = summ.map(|s| h::find_all(s, &["p"])).unwrap_or_default();
        let stats = ps.iter().skip(1).map(|p| h::txt(*p)).collect::<Vec<_>>().join(" ");
        let (accrued, used) = accrued_used(&stats);
        let mut projects = Vec::new();
        for tr in h::select(det, "table tr") {
            let tds = h::tds(tr);
            if tds.len() >= 2 {
                let (pa, pu) = accrued_used(&h::txt(tds[1]));
                projects.push(json!({"project": h::txt(tds[0]), "total_accrued": opt_f(pa), "used": opt_f(pu)}));
            }
        }
        out.push(json!({"company": ps.first().map(|p| h::txt(*p)), "total_accrued": opt_f(accrued),
                        "used": opt_f(used), "projects": projects}));
    }
    out
}

fn parse_pto_project(det: El<'_>) -> Value {
    let summary = h::find(det, &["summary"]);
    let ps = summary.map(|s| h::find_all(s, &["p"])).unwrap_or_default();
    let name = ps.first().map(|p| h::txt(*p));
    let badge = summary.and_then(|s| h::select_one(s, ".badge"));
    let stats = ps.iter().skip(1).map(|p| h::txt(*p)).collect::<Vec<_>>().join(" ");
    let m_used: Option<f64> = h::re(r"Used To-Date:\s*([\d.]+)\s*hrs?").captures(&stats).and_then(|c| c[1].parse().ok());
    let m_pend: Option<f64> = h::re(r"Pending:\s*([\d.]+)\s*hrs?").captures(&stats).and_then(|c| c[1].parse().ok());
    let link = summary.and_then(|s| h::find_attr_re(s, "a", "href", &h::re(r"/paid-time-off/new")));
    let mut history = Vec::new();
    if let Some(table) = h::find(det, &["table"]) {
        let headers: Vec<String> = h::find_all(table, &["th"]).into_iter().map(h::txt).collect();
        for tr in h::select(table, "tbody tr") {
            let cells: Vec<String> = h::tds(tr).into_iter().map(h::txt).collect();
            if cells.is_empty() {
                continue;
            }
            let row = zip_dict(&headers, &cells);
            let get = |k: &str| row.get(k).and_then(Value::as_str).map(str::to_string);
            let hrs = get("Hours (per day)").filter(|s| !s.is_empty()).and_then(|s| hours(&format!("{s} hrs")));
            let href = h::select_one(tr, "a[href]").map(|a| h::attr_or(a, "href").to_string());
            history.push(json!({"date": get("Date"), "rate": get("Rate"), "hours": opt_f(hrs),
                                "status": get("Status"), "href": href}));
        }
    }
    json!({
        "project": name,
        "project_id": link.and_then(|l| h::id_from(h::attr_or(l, "href"), "projects")),
        "status": badge.map(h::txt),
        "used_to_date": opt_f(m_used),
        "pending": opt_f(m_pend),
        "request_url": link.map(|l| h::attr_or(l, "href")),
        "request_note": link.and_then(|l| h::attr(l, "data-tippy-content")),
        "history": history,
    })
}

pub fn sick_leave(wb: &mut Wrapbook, company: Option<&str>) -> Result<Value> {
    let mut data = parse_sick_leave(&wb.get_html("/u/worker/paid-time-off", None)?);
    if let Some(c) = company.filter(|c| !c.is_empty()) {
        let needle = c.to_lowercase();
        for k in ["companies", "inactive_companies"] {
            if let Some(Value::Array(list)) = data.get_mut(k) {
                list.retain(|x| x["company"].as_str().unwrap_or("").to_lowercase().contains(&needle));
            }
        }
    }
    Ok(data)
}

fn form_names(form: El<'_>, tags: &[&str]) -> Vec<Value> {
    h::find_all(form, tags)
        .into_iter()
        .filter_map(|x| h::attr(x, "name"))
        .filter(|n| !n.is_empty() && *n != "authenticity_token")
        .map(|n| json!(n))
        .collect()
}

/// The 'Submit Sick Time' modal: fields, allowed date range, available hours, policy.
pub fn parse_sick_leave_form(html: &str) -> Result<Value> {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let Some(form) = h::find_attr_re(root, "form", "action", &h::re(r"/paid-time-off$")) else {
        return Err(err!(KIND, "Sick time request form not found"));
    };
    let named = |tag: &'static str, name: &'static str| {
        h::find_by(form, move |e| h::tag(e) == tag && h::attr(e, "name") == Some(name))
    };
    let loc = named("select", "payable_paid_time_off_request[project_worker_location_id]");
    let fp = h::find_by(form, |e| h::has_attr(e, "data-flatpickr"));
    let cfg: Value = fp
        .and_then(|f| serde_json::from_str::<Value>(h::attr_or(f, "data-flatpickr")).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let date_in = named("input", "payable_paid_time_off_request[date]");
    let hours_in = named("input", "payable_paid_time_off_request[detail_attributes][hours]");
    let rate = named("input", "payable_paid_time_off_request[rate_id]");
    let notes = named("textarea", "payable_paid_time_off_request[notes]");
    let avail = h::select_one(form, ".modal-pto-request__available-time-amount");
    let mut policy = Map::new();
    let pol = h::find_by(form, |e| h::attr(e, "id") == Some("policy_details"))
        .or_else(|| h::find_by(root, |e| h::attr(e, "id") == Some("policy_details")));
    if let Some(pol) = pol {
        for mb in h::select(pol, ".metric-block") {
            policy.insert(
                t(h::select_one(mb, ".metric-block__label")),
                json!(t(h::select_one(mb, ".metric-block__metric"))),
            );
        }
    }
    let proj = h::select_one(form, ".modal-expense__project-name");
    let work_locations: Vec<Value> = loc
        .map(|l| h::find_all(l, &["option"]))
        .unwrap_or_default()
        .into_iter()
        .filter(|o| !h::attr_or(*o, "value").is_empty())
        .map(|o| json!({"id": h::attr(o, "value"), "label": h::txt(o)}))
        .collect();
    let max_hours = hours_in
        .and_then(|x| h::attr(x, "max"))
        .filter(|s| !s.is_empty())
        .and_then(|s| s.trim().parse::<f64>().ok());
    Ok(json!({
        "action": h::attr(form, "action"),
        "project": nz(t(proj)),
        "fields": form_names(form, &["input", "select", "textarea"]),
        "work_locations": work_locations,
        "rate_id": rate.and_then(|r| h::attr(r, "value")),
        "date_default": date_in.and_then(|d| h::attr(d, "value")),
        "min_date": cfg.get("minDate").cloned().unwrap_or(Value::Null),
        "max_date": cfg.get("maxDate").cloned().unwrap_or(Value::Null),
        "max_hours": opt_f(max_hours),
        "available_hours": opt_f(avail.and_then(|a| hours(&h::txt(a)))),
        "notes_max_length": notes
            .and_then(|n| h::attr(n, "maxlength"))
            .filter(|s| !s.is_empty())
            .and_then(|s| s.trim().parse::<i64>().ok()),
        "policy": policy,
    }))
}

pub fn sick_leave_form(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/paid-time-off/new"), Some("modal_frame"))?;
    let mut d = parse_sick_leave_form(&html)?;
    d["project_id"] = json!(project_id);
    Ok(d)
}

fn iso_date(s: &str) -> Option<chrono::NaiveDate> {
    if !h::re(r"^\d{4}-\d{2}-\d{2}$").is_match(s) {
        return None;
    }
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// Problems Wrapbook would reject (or that need attention). Empty list = looks fine.
pub fn check_sick_request(form: &Value, date: &str, hours: f64) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(d) = iso_date(date) else {
        return vec![format!("Date {} is not YYYY-MM-DD", pyrepr_str(date))];
    };
    if let Some(min) = form["min_date"].as_str().filter(|s| !s.is_empty())
        && iso_date(min).is_some_and(|m| d < m)
    {
        problems.push(format!("{date} is before the earliest allowed date {min}"));
    }
    if let Some(max) = form["max_date"].as_str().filter(|s| !s.is_empty())
        && iso_date(max).is_some_and(|m| d > m)
    {
        problems.push(format!("{date} is after the latest allowed date {max}"));
    }
    let hs = crate::ctx::pyfloat(hours);
    if hours <= 0.0 {
        problems.push("Hours must be more than 0".into());
    }
    if let Some(mx) = form["max_hours"].as_f64()
        && hours > mx
    {
        problems.push(format!("Hours {hs} is over the per-day maximum {}", crate::ctx::pystr(&form["max_hours"])));
    }
    if let Some(av) = form["available_hours"].as_f64()
        && hours > av
    {
        problems.push(format!("Hours {hs} is more than the {} h available", crate::ctx::pystr(&form["available_hours"])));
    }
    problems
}

/// Fill the Submit Sick Time form. Dry run (FormData only) unless apply=true.
pub fn sick_leave_request(
    wb: &mut Wrapbook,
    project_id: i64,
    date: &str,
    hours: f64,
    notes: &str,
    location_id: Option<&str>,
    apply: bool,
) -> Result<Value> {
    let form_info = sick_leave_form(wb, project_id)?;
    let problems = check_sick_request(&form_info, date, hours);
    let location_id = location_id.filter(|l| !l.is_empty());
    if let Some(loc) = location_id {
        let offered = form_info["work_locations"]
            .as_array()
            .map(|a| a.iter().any(|w| w["id"].as_str() == Some(loc)))
            .unwrap_or(false);
        if !offered {
            return Err(err!(KIND, "Work location {loc} is not offered. Options: {}", pyrepr(&form_info["work_locations"])));
        }
    }
    if let Some(max) = form_info["notes_max_length"].as_i64().filter(|m| *m != 0)
        && !notes.is_empty()
        && notes.chars().count() as i64 > max
    {
        return Err(err!(KIND, "Notes are limited to {max} characters"));
    }
    let action = format!("/u/projects/{project_id}/paid-time-off");
    let sel = format!(r#"form[action="{action}"]"#);
    let mut tab = wb.tab(&format!("/u/projects/{project_id}/paid-time-off/new"))?;
    if tab.count(&sel)? == 0 {
        return Err(err!(KIND, "Sick time request form not found on the page"));
    }
    let res = tab.eval(JS_FILL_SICK, json!([sel, date, num(hours), notes, location_id]))?;
    if let Some(e) = res.get("error").filter(|e| !e.is_null()) {
        return Err(err!(KIND, "{}", e.as_str().unwrap_or("error")));
    }
    let form_data: Vec<Value> = res["form_data"]
        .as_array()
        .map(|a| a.iter().filter(|x| x[0] != "authenticity_token").cloned().collect())
        .unwrap_or_default();
    let mut result = json!({
        "project_id": project_id, "action": action, "method": "POST",
        "form_data": form_data, "date_value": res["date_value"],
        "available_hours": form_info["available_hours"],
        "allowed_dates": [form_info["min_date"], form_info["max_date"]],
        "policy": form_info["policy"], "problems": problems, "applied": false,
    });
    if apply {
        if !problems.is_empty() {
            return Err(err!(KIND, "Not submitting: {}", problems.join("; ")));
        }
        let status =
            tab.act_and_wait_response(JS_CLICK_SUBMIT_SICK, json!(sel), "POST", &action, Duration::from_secs(60))?;
        result["applied"] = json!(true);
        result["response_status"] = json!(status);
    }
    Ok(result)
}

/// `locator('<form> button[type=submit]:not(.button--secondary)').filter(has_text="Submit").click()`
const JS_CLICK_SUBMIT_SICK: &str = r##"sel => {
  const all = [...document.querySelectorAll(sel + ' button[type=submit]:not(.button--secondary)')]
    .filter(b => (b.textContent || '').toLowerCase().includes('submit'));
  if (all.length !== 1) throw new Error('expected one Submit button, found ' + all.length);
  all[0].scrollIntoView({block: 'center'}); all[0].click();
}"##;

const JS_FILL_SICK: &str = r##"
([sel, date, hours, notes, loc]) => {
  const form = document.querySelector(sel);
  const set = (name, v) => {
    const el = form.querySelector(`[name="${name}"]`);
    if (!el) return `Field ${name} not found`;
    const fp = el._flatpickr || el.closest('.flatpickr')?._flatpickr;
    if (fp && name.endsWith('[date]')) fp.setDate(v, true, 'Y-m-d'); else el.value = v;
    el.dispatchEvent(new Event('input', {bubbles: true}));
    el.dispatchEvent(new Event('change', {bubbles: true}));
    return null;
  };
  if (loc) { const e = set('payable_paid_time_off_request[project_worker_location_id]', loc); if (e) return {error: e}; }
  for (const [n, v] of [['payable_paid_time_off_request[date]', date],
                        ['payable_paid_time_off_request[detail_attributes][hours]', hours],
                        ['payable_paid_time_off_request[notes]', notes]]) {
    const e = set(n, v); if (e) return {error: e};
  }
  const fd = [...new FormData(form).entries()]
    .map(([k, v]) => [k, v instanceof File ? `<file ${v.name} ${v.size}B>` : v]);
  return {form_data: fd, date_value: form.querySelector('[name="payable_paid_time_off_request[date]"]').value};
}
"##;

// ── timecard notes ───────────────────────────────────────────────────────

/// The notes drawer shell: where the list loads from, and whether you can add a note.
pub fn parse_notes_drawer(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let frame = h::find_attr_re(root, "turbo-frame", "id", &h::re(r"^notes_payables_submission_\d+"));
    let form = h::find_attr_re(root, "form", "action", &h::re(r"/notes$"));
    let banner = h::select_one(root, ".drawer__footer .inline-banner__title, .drawer__footer .inline-banner__text");
    json!({
        "list_src": frame.and_then(|f| h::attr(f, "src")),
        "list_frame": frame.and_then(|f| h::attr(f, "id")),
        "can_add": form.is_some(),
        "form_action": form.and_then(|f| h::attr(f, "action")),
        "form_fields": form.map(|f| form_names(f, &["input", "textarea"])).unwrap_or_default(),
        "read_only_reason": if form.is_some() { Value::Null } else { nz(t(banner)) },
    })
}

/// The lazily loaded notes list. Wrapbook shows 'No notes to display' when empty.
///
/// The markup of a filled list hasn't been seen yet, so each note-like block is read loosely:
/// author (bold/semibold text), time (<time> or a date-looking line) and the rest as the body.
pub fn parse_notes(html: &str) -> Value {
    let doc = h::soup(html);
    let docroot = h::root(&doc);
    let frame = h::find(docroot, &["turbo-frame"]);
    let root = frame.unwrap_or(docroot);
    if h::txt(root).contains("No notes to display") {
        return json!([]);
    }
    let mut blocks = h::select(
        root,
        r#"[id^="payables_note_"], [id^="note_"], [class*="payable-note"]:not(form):not([class*="__form"])"#,
    );
    if blocks.is_empty() {
        // `root.find_all(recursive=False)`: the frame's children, or the document's (just <html>).
        let kids = if frame.is_some() { h::children(root) } else { vec![docroot] };
        blocks = kids
            .into_iter()
            .filter(|c| h::tag(*c) != "turbo-frame" && !h::classes(*c).join(" ").contains("inline-banner"))
            .collect();
        while blocks.len() == 1 && !h::children(blocks[0]).is_empty() {
            let inner = h::children(blocks[0]);
            if inner.len() == 1 || inner.iter().all(|x| ["div", "li", "article"].contains(&h::tag(*x))) {
                blocks = inner;
            } else {
                break;
            }
        }
    }
    let when_re = h::re(r"\b(\d{1,2}:\d{2}\s*[AP]M|[A-Z][a-z]{2} \d{1,2}, \d{4}|ago)\b");
    let id_re = h::re(r"(\d+)$");
    let mut notes = Vec::new();
    for b in blocks {
        let text = h::txt(b);
        if text.is_empty() {
            continue;
        }
        let author_el = h::select_one(b, "strong, b, [class*=semibold], [class*=author], [class*=name]");
        let time_el = h::find(b, &["time"]);
        let lines = h::lines(b);
        let when: Option<String> = match time_el {
            Some(te) => {
                let dt = h::attr_or(te, "datetime");
                Some(if dt.is_empty() { h::txt(te) } else { dt.to_string() })
            }
            None => lines.iter().find(|l| when_re.is_match(l)).cloned(),
        };
        let author = author_el.map(h::txt);
        let time_txt = time_el.map(h::txt);
        let body = lines
            .iter()
            .filter(|l| Some(*l) != author.as_ref() && Some(*l) != when.as_ref() && Some(*l) != time_txt.as_ref())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        let id = id_re.captures(h::attr_or(b, "id")).and_then(|m| m[1].parse::<i64>().ok());
        notes.push(json!({"id": id, "author": author, "time": when,
                          "body": if body.is_empty() { text } else { body }}));
    }
    Value::Array(notes)
}

/// Note count from the timecard page's notes button: 'View notes (N)', or 'Add note' when none.
pub fn parse_notes_count(timecard_html: &str) -> Option<i64> {
    let doc = h::soup(timecard_html);
    let root = h::root(&doc);
    let link = h::find_attr_re(root, "a", "href", &h::re(r"/notes_drawer$"));
    let text = link.map(h::txt).unwrap_or_else(|| h::txt(root));
    if let Some(m) = h::re(r"View notes \((\d+)\)").captures(&text) {
        return m[1].parse().ok();
    }
    if link.is_some() && h::re(r"^Add notes?$").is_match(&text) { Some(0) } else { None }
}

pub fn timecard_notes(wb: &mut Wrapbook, project_id: i64, submission_id: i64) -> Result<Value> {
    let base = format!("/u/projects/{project_id}/submissions/{submission_id}");
    let drawer = parse_notes_drawer(&wb.get_html(&format!("{base}/notes_drawer"), Some("drawer_frame"))?);
    let src = drawer["list_src"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(format!("{base}/notes"));
    let frame = drawer["list_frame"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(format!("notes_payables_submission_{submission_id}"));
    let notes = parse_notes(&wb.get_html(&src, Some(&frame))?);
    let count = parse_notes_count(&wb.get_html(&base, None)?);
    Ok(json!({"project_id": project_id, "submission_id": submission_id, "count": count, "notes": notes,
              "can_add": drawer["can_add"], "read_only_reason": drawer["read_only_reason"],
              "form_action": drawer["form_action"], "form_fields": drawer["form_fields"]}))
}

/// Type a note into the timecard's notes form. Dry run (FormData only) unless apply=true.
pub fn add_note(wb: &mut Wrapbook, project_id: i64, submission_id: i64, text: &str, apply: bool) -> Result<Value> {
    if text.trim().is_empty() {
        return Err(err!(KIND, "Note text is empty"));
    }
    let base = format!("/u/projects/{project_id}/submissions/{submission_id}");
    let action = format!("{base}/notes");
    let sel = format!(r#"form[action="{action}"]"#);
    let mut tab = wb.tab(&format!("{base}/notes_drawer"))?;
    if tab.count(&sel)? == 0 {
        let banner =
            tab.eval_expr("[...document.querySelectorAll('.inline-banner__title')].map(e => e.innerText.trim())")?;
        let first = banner.get(0).and_then(Value::as_str);
        return Err(err!(
            KIND,
            "Notes can't be added to this timecard{}",
            first.map(|b| format!(": {b}")).unwrap_or_default()
        ));
    }
    tab.fill(&format!(r#"{sel} textarea[name="payables_note[body]"]"#), text)?;
    let fd = tab.eval("sel => [...new FormData(document.querySelector(sel)).entries()]", json!(sel))?;
    let form_data: Vec<Value> = fd
        .as_array()
        .map(|a| a.iter().filter(|x| x[0] != "authenticity_token").cloned().collect())
        .unwrap_or_default();
    let mut result = json!({"project_id": project_id, "submission_id": submission_id, "action": action,
                            "method": "POST", "form_data": form_data, "applied": false});
    if apply {
        let status = tab.act_and_wait_response(
            "sel => { const b = document.querySelector(sel + ' button[type=submit]'); \
             if (!b) throw new Error('submit button not found'); b.scrollIntoView({block: 'center'}); b.click(); }",
            json!(sel),
            "POST",
            &action,
            Duration::from_secs(60),
        )?;
        result["applied"] = json!(true);
        result["response_status"] = json!(status);
    }
    Ok(result)
}

// ── project contacts ─────────────────────────────────────────────────────

/// Project dashboard Actions menu: 'Email project contact' (mailto) and 'Request to add an agent'.
pub fn parse_project_contacts(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let mut contacts: Vec<(String, String)> = Vec::new();
    for a in h::find_all_attr_re(root, "a", "href", &h::re(r"(?i)^mailto:")) {
        let href = h::attr_or(a, "href");
        let after = href.split_once(':').map(|x| x.1).unwrap_or("");
        let email = after.split('?').next().unwrap_or("").to_string();
        if !email.is_empty() && !contacts.iter().any(|c| c.1 == email) {
            let role = h::txt(a);
            contacts.push((if role.is_empty() { "Email".into() } else { role }, email));
        }
    }
    let agent = h::find_attr_re(root, "a", "href", &h::re(r"/representation_request/new$"));
    json!({
        "contacts": contacts.into_iter().map(|(r, e)| json!({"role": r, "email": e})).collect::<Vec<_>>(),
        "agent_request_url": agent.and_then(|a| h::attr(a, "href")),
    })
}

pub fn parse_agent_request_form(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let Some(form) = h::find_attr_re(root, "form", "action", &h::re(r"/representation_request$")) else {
        return json!({});
    };
    json!({"action": h::attr(form, "action"), "fields": form_names(form, &["input", "select", "textarea"])})
}

pub fn project_contacts(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    let details_html = wb.get_html(&format!("/u/projects/{project_id}/details"), None)?;
    let mut d = parse_project_contacts(&details_html);
    d["project_id"] = json!(project_id);
    d["title"] = parse::parse_project_details(&details_html).get("title").cloned().unwrap_or(Value::Null);
    if let Some(url) = d["agent_request_url"].as_str().filter(|u| !u.is_empty()).map(str::to_string) {
        d["agent_request_form"] = match wb.get_html(&url, Some("modal_frame")) {
            Ok(html) => parse_agent_request_form(&html),
            Err(_) => json!({}),
        };
    }
    Ok(d)
}
