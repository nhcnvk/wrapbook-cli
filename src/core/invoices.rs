//! Contractor invoices, PCards and the agent (representation) request.
//! Port of wrapbook_cli/core/invoices.py.
//!
//! What Wrapbook actually shows a worker:
//!
//! - A contractor deal ("Rate: Invoice based payment") has no separate invoice
//!   object or route on the worker side. The worker's "invoice" is the weekly
//!   submission at /u/projects/<pid>/submissions/<sid>; its line items are expenses
//!   and kit/box fees, each opened in a modal (/u/projects/<pid>/<kind>/<item_id>).
//!   Payments are ordinary worker payments with a paystub PDF; there is no invoice PDF.
//! - A new invoice is a new weekly submission: the "New timecard" modal at
//!   /u/projects/<pid>/submissions/new (POST /u/projects/<pid>/submissions, field start_date).
//! - PCards: no worker route, nav link or data on this account.
//! - Agent request: modal /u/projects/<pid>/representation_request/new, POST
//!   /u/projects/<pid>/representation_request, field representation_request[agent_email].

use crate::backend::Wrapbook;
use crate::core::{parse, projects};
use crate::ctx::pystr;
use crate::err;
use crate::error::Result;
use crate::html::{self as h, El};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

pub const INVOICE_RATE: &str = "Invoice based payment";
pub const ITEM_KINDS: [&str; 10] = [
    "kit-rentals", "expenses", "meal-per-diems", "mileages", "wardrobes", "car-allowances",
    "cell-phone-allowances", "computer-allowances", "living-allowances", "meal-allowances",
];
pub const PCARD_PROBES: [&str; 2] = ["/u/pcards", "/u/worker/pcards"];

const KIND: &str = "InvoiceError";

fn nz(s: String) -> Value {
    if s.is_empty() { Value::Null } else { Value::String(s) }
}

fn t(e: Option<El<'_>>) -> String {
    h::txt_opt(e)
}

// ── parsers (pure) ───────────────────────────────────────────────────────

/// True for a contractor deal paid by invoice (from a /u/projects card or a dashboard header).
pub fn is_invoice_based(project: &Value) -> bool {
    let rate = project["rate"].as_str().unwrap_or("").trim().to_lowercase();
    let deal = project["deal"].as_str().unwrap_or("").trim().to_lowercase();
    let inv = INVOICE_RATE.to_lowercase();
    rate == inv || deal.contains(&inv)
}

/// Dashboard header of /u/projects/<pid>/details: title, metrics and the Actions menu.
pub fn parse_project_header(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let mut metrics: Map<String, Value> = Map::new();
    for blk in h::select(root, "#project_worker_metrics .metric-block") {
        let label = t(h::select_one(blk, ".metric-block__label-text"));
        if !label.is_empty() {
            metrics.insert(label, nz(t(h::select_one(blk, ".metric-block__metric"))));
        }
    }
    let actions: Vec<Value> = h::select(root, "#project_worker_actions_dropdown .dropdown-menu__item")
        .into_iter()
        .map(h::txt)
        .filter(|a| !a.is_empty())
        .map(Value::String)
        .collect();
    let agent = h::find_attr_re(root, "a", "href", &h::re(r"/representation_request/new$"));
    let m = |k: &str| metrics.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "name": nz(t(h::select_one(root, ".page-header__title"))),
        "company": nz(t(h::select_one(root, ".page-header__description"))),
        "dates": m("Start/end dates"),
        "role": m("Role"),
        "rate": m("Rate"),
        "payday": m("Payday"),
        "department": m("Department"),
        "actions": actions,
        "agent_request_path": agent.and_then(|a| h::attr(a, "href")),
        "has_agent": h::find_string(root, &h::re(r"has an agent for this deal")).is_some() && agent.is_none(),
    })
}

/// Text of `el` with the subtree rooted at `skip` left out (BeautifulSoup `skip.extract()` then `_txt(el)`).
fn txt_skipping(el: El<'_>, skip: Option<El<'_>>) -> String {
    let mut parts = Vec::new();
    for n in el.descendants() {
        if let Some(tx) = h::text_node(n) {
            if skip.is_some_and(|s| n.ancestors().any(|a| a.id() == s.id())) {
                continue;
            }
            let tx = tx.trim();
            if !tx.is_empty() {
                parts.push(tx);
            }
        }
    }
    h::squash(&parts.join(" "))
}

/// Python `round(sum(i["total"] or 0 ...), 2)`: an int 0 when nothing contributes a float.
fn items_total(items: &[Value]) -> Value {
    let mut sum = 0.0;
    let mut any = false;
    for i in items {
        if let Some(x) = i["total"].as_f64()
            && x != 0.0
        {
            any = true;
            sum += x;
        }
    }
    if any { json!(h::round2(sum)) } else { json!(0) }
}

/// A contractor submission (the worker's weekly invoice): header, deal, line items.
pub fn parse_invoice(html: &str, submission_id: Option<i64>) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let mut week: Option<String> = None;
    let mut status: Value = Value::Null;
    if let Some(btn) = h::select_one(root, r#"[data-tracking-id="timecard.worker-week-selector"]"#) {
        let badge = h::select_one(btn, ".badge");
        status = nz(t(badge));
        let w = txt_skipping(btn, badge);
        week = if w.is_empty() { None } else { Some(w) };
    }
    if week.is_none()
        && let Some(sid) = submission_id.filter(|s| *s != 0)
    {
        let a = h::find_attr_re(root, "a", "href", &h::re(&format!(r"/submissions/{sid}$")));
        week = a.and_then(|a| h::re(r"^[A-Z][a-z]{2} \d{2}, \d{4}").find(&h::txt(a)).map(|m| m.as_str().to_string()));
    }
    let deal = h::select_one(root, "details.accordion .accordion__content");
    let kind_re = h::re(r"/u/projects/\d+/[a-z-]+/\d+");
    let kind_cap = h::re(r"/u/projects/\d+/([a-z-]+)/(\d+)");
    let mut items: Vec<Value> = Vec::new();
    for table in h::find_all(root, &["table"]) {
        let (headers, rows) = h::table_rows(table);
        if headers.len() < 2 || headers[0] != "Date" || headers[1] != "Type" {
            continue;
        }
        for tr in rows {
            let cells: Vec<String> = h::tds(tr).into_iter().map(h::txt).collect();
            let row = h::zip_row(&headers, &cells);
            let g = |k: &str| h::get(&row, k);
            let href = h::find_attr_re(tr, "a", "href", &kind_re).map(|a| h::attr_or(a, "href").to_string());
            let m = href.as_deref().and_then(|hr| kind_cap.captures(hr));
            items.push(json!({
                "date": g("Date"), "type": g("Type"), "units": g("Units"),
                "status": g("Status"), "payment": g("Payment"),
                "total": h::money(g("Total amount")),
                "kind": m.as_ref().map(|c| c[1].to_string()),
                "item_id": m.as_ref().and_then(|c| c[2].parse::<i64>().ok()),
                "href": href,
            }));
        }
    }
    let heading = t(h::select_one(root, ".page-header__description"));
    let deal_txt = t(deal);
    let total = items_total(&items);
    json!({
        "week_ending": week,
        "status": status,
        "deal": nz(h::squash(&deal_txt)),
        "description": nz(heading),
        "invoice_based": deal_txt.to_lowercase().contains(&INVOICE_RATE.to_lowercase()),
        "items": items,
        "items_total": total,
        "notices": if h::find_string(root, &h::re(r"W-9 form required")).is_some() {
            json!(["W-9 form required for kit rentals"])
        } else {
            json!([])
        },
    })
}

/// An expense/allowance modal (table.table-modal-expense label/value pairs + footer total).
pub fn parse_item(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let mut fields: Map<String, Value> = Map::new();
    let mut files: Vec<Value> = Vec::new();
    let mut payment_id: Option<i64> = None;
    let pay_re = h::re(r"/worker_payments/\d+");
    for table in h::select(root, "table.table-modal-expense") {
        let ths: Vec<String> = h::find_all(table, &["th"]).into_iter().map(h::txt).collect();
        let tds = h::find_all(table, &["td"]);
        for (label, td) in ths.iter().zip(tds.iter()) {
            fields.insert(label.clone(), nz(h::txt(*td)));
            if label.starts_with("Attached") {
                files = h::find_all(*td, &["a"]).into_iter().map(|a| json!(h::txt(a))).collect();
            }
            if let Some(pa) = h::find_attr_re(*td, "a", "href", &pay_re) {
                payment_id = h::id_from(h::attr_or(pa, "href"), "worker_payments");
            }
        }
    }
    let total = h::select_one(root, ".modal-expense__amt");
    let title = t(h::select_one(root, "#modal-title"));
    let f = |k: &str| fields.get(k).and_then(Value::as_str).map(str::to_string);
    let first = |a: &str, b: &str| f(a).or_else(|| f(b));
    let kind = h::re(r"^View\s+").replace(&title, "").into_owned();
    json!({
        "title": nz(title.clone()),
        "type": nz(kind),
        "date": f("Date of expense"),
        "amount": h::money(first("Amount", "Daily amount").as_deref()),
        "work_location": f("Work location"),
        "notes": first("Notes", "List kit items"),
        "attachments": files,
        "status": f("Status"),
        "payment": f("Payment"),
        "payment_id": payment_id,
        "total": total.and_then(|tt| h::money(Some(&h::txt(tt)))),
        "fields": fields,
    })
}

/// The 'New timecard' modal, which is how a contractor starts a week's invoice.
pub fn parse_new_invoice_form(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let Some(form) = h::find_attr_re(root, "form", "action", &h::re(r"/u/projects/\d+/submissions$")) else {
        return json!({"available": false, "action": null, "weeks": []});
    };
    let sel = h::find_by(form, |e| h::tag(e) == "select" && h::attr(e, "name") == Some("start_date"));
    let weeks: Vec<Value> = sel
        .map(|s| h::find_all(s, &["option"]))
        .unwrap_or_default()
        .into_iter()
        .filter(|o| !h::attr_or(*o, "value").is_empty())
        .map(|o| json!({"start_date": h::attr(o, "value"), "week_ending": h::txt(o), "selected": h::has_attr(o, "selected")}))
        .collect();
    let fields: BTreeSet<&str> = h::find_all(form, &["input", "select"])
        .into_iter()
        .filter_map(|i| h::attr(i, "name"))
        .filter(|n| !n.is_empty() && *n != "authenticity_token")
        .collect();
    let method = h::attr(form, "method").filter(|m| !m.is_empty()).unwrap_or("post").to_uppercase();
    json!({"available": true, "action": h::attr(form, "action"), "method": method,
           "fields": fields.into_iter().collect::<Vec<_>>(), "weeks": weeks})
}

pub fn parse_agent_form(html: &str) -> Value {
    let doc = h::soup(html);
    let root = h::root(&doc);
    let Some(form) = h::find_attr_re(root, "form", "action", &h::re(r"/representation_request$")) else {
        return json!({"available": false});
    };
    let inp = h::find_by(form, |e| {
        h::tag(e) == "input" && h::attr(e, "name") == Some("representation_request[agent_email]")
    });
    let buttons: Vec<Value> = h::find_all(form, &["button"])
        .into_iter()
        .map(h::txt)
        .filter(|b| !b.is_empty())
        .map(Value::String)
        .collect();
    let method = h::attr(form, "method").filter(|m| !m.is_empty()).unwrap_or("post").to_uppercase();
    json!({
        "available": true,
        "title": nz(t(h::doc_select_one(&doc, "#modal-title"))),
        "action": h::attr(form, "action"),
        "method": method,
        "field": inp.and_then(|i| h::attr(i, "name")),
        "required": inp.is_some_and(|i| h::has_attr(i, "required")),
        "buttons": buttons,
        "message": nz(t(h::select_one(form, ".modal__content p"))),
    })
}

pub fn pcard_links(html: &str) -> Value {
    let doc = h::soup(html);
    let a_re = h::re(r"(?i)p-?card|card[_-]transactions|spend[_-]?card");
    let text_re = h::re(r"(?i)\bp-?card\b");
    let links: Vec<Value> = h::doc_select(&doc, "a[href]")
        .into_iter()
        .filter(|a| a_re.is_match(h::attr_or(*a, "href")) || text_re.is_match(&h::txt(*a)))
        .map(|a| json!({"text": h::txt(a), "href": h::attr_or(a, "href")}))
        .collect();
    Value::Array(links)
}

// ── live reads ───────────────────────────────────────────────────────────

pub fn project_header(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    let mut d = parse_project_header(&wb.get_html(&format!("/u/projects/{project_id}/details"), None)?);
    d["project_id"] = json!(project_id);
    d["invoice_based"] = json!(is_invoice_based(&d));
    Ok(d)
}

pub fn invoice_projects(wb: &mut Wrapbook) -> Result<Vec<Value>> {
    let data = projects::list_projects(wb, false)?;
    Ok(data["current"].as_array().cloned().unwrap_or_default().into_iter().filter(is_invoice_based).collect())
}

pub fn list_invoices(wb: &mut Wrapbook, project_id: Option<i64>) -> Result<Value> {
    let targets: Vec<(Value, Value)> = if let Some(pid) = project_id.filter(|p| *p != 0) {
        let hd = project_header(wb, pid)?;
        if hd["invoice_based"] != json!(true) {
            return Err(err!(
                KIND,
                "Project {pid} is not an invoice-based (contractor) deal (rate: {}). Use `status submissions` for timecards.",
                pystr(&hd["rate"])
            ));
        }
        vec![(json!(pid), hd["name"].clone())]
    } else {
        invoice_projects(wb)?.into_iter().map(|p| (p["id"].clone(), p["name"].clone())).collect()
    };
    let mut out = Vec::new();
    for (pid, name) in targets {
        let details = projects::project_details(wb, pid.as_i64().unwrap_or(0))?;
        for s in details["submissions"].as_array().cloned().unwrap_or_default() {
            out.push(json!({"project_id": pid, "project": name, "invoice_id": s["id"],
                            "week_ending": s["week_ending"], "items": s["allowances"], "gross": s["gross"],
                            "status": s["status"], "payments": s["payments"], "created": s["created"],
                            "editable": s["editable"]}));
        }
    }
    Ok(Value::Array(out))
}

pub fn find_invoice_project(wb: &mut Wrapbook, invoice_id: i64) -> Result<i64> {
    for p in invoice_projects(wb)? {
        let pid = p["id"].as_i64().unwrap_or(0);
        let details = projects::project_details(wb, pid)?;
        if details["submissions"].as_array().is_some_and(|a| a.iter().any(|s| s["id"].as_i64() == Some(invoice_id))) {
            return Ok(pid);
        }
    }
    Err(err!(KIND, "Invoice {invoice_id} is not on any current invoice-based project; pass --project"))
}

pub fn item_detail(wb: &mut Wrapbook, project_id: i64, kind: &str, item_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/{kind}/{item_id}"), Some("modal_frame"))?;
    let mut d = parse_item(&html);
    d["project_id"] = json!(project_id);
    d["kind"] = json!(kind);
    d["item_id"] = json!(item_id);
    Ok(d)
}

fn item_key(i: &Value) -> String {
    format!("{}|{}", i["kind"], i["item_id"])
}

pub fn get_invoice(wb: &mut Wrapbook, project_id: i64, invoice_id: i64, details: bool, max_pages: usize) -> Result<Value> {
    let mut path = format!("/u/projects/{project_id}/submissions/{invoice_id}");
    let mut inv: Option<Value> = None;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for _ in 0..max_pages {
        let html = wb.get_html(&path, None)?;
        let page = parse_invoice(&html, Some(invoice_id));
        let page_items = page["items"].as_array().cloned().unwrap_or_default();
        match inv.as_mut() {
            None => inv = Some(page),
            Some(i) => {
                if let Some(Value::Array(items)) = i.get_mut("items") {
                    items.extend(page_items.iter().filter(|x| !seen.contains(&item_key(x))).cloned());
                }
            }
        }
        seen.extend(page_items.iter().map(item_key));
        match parse::next_page_link(&html) {
            Some(nxt) if !nxt.is_empty() && nxt != path => path = nxt,
            _ => break,
        }
    }
    let mut inv = inv.ok_or_else(|| err!("WrapbookError", "No pages fetched for invoice {invoice_id}"))?;
    let total = items_total(inv["items"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    inv["items_total"] = total;
    let dets = projects::project_details(wb, project_id)?;
    let row = dets["submissions"].as_array().and_then(|a| a.iter().find(|s| s["id"].as_i64() == Some(invoice_id)));
    let (gross, payments, created) = match row {
        Some(r) => (r["gross"].clone(), r["payments"].clone(), r["created"].clone()),
        None => (Value::Null, Value::Null, Value::Null),
    };
    inv["project_id"] = json!(project_id);
    inv["invoice_id"] = json!(invoice_id);
    inv["gross"] = gross;
    inv["payments"] = payments;
    inv["created"] = created;
    if details {
        let n = inv["items"].as_array().map(Vec::len).unwrap_or(0);
        for idx in 0..n {
            let it = inv["items"][idx].clone();
            let (Some(kind), Some(item_id)) = (it["kind"].as_str().filter(|k| !k.is_empty()), it["item_id"].as_i64().filter(|i| *i != 0)) else {
                continue;
            };
            let d = item_detail(wb, project_id, kind, item_id)?;
            for k in ["amount", "work_location", "notes", "attachments", "payment_id"] {
                inv["items"][idx][k] = d[k].clone();
            }
        }
    }
    let mut ids: BTreeSet<i64> = BTreeSet::new();
    for i in inv["items"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(p) = i["payment_id"].as_i64().filter(|p| *p != 0) {
            ids.insert(p);
        }
    }
    inv["payment_ids"] = json!(ids.into_iter().collect::<Vec<_>>());
    Ok(inv)
}

/// Python `os.path.splitext`.
fn splitext(p: &str) -> (String, String) {
    let slash = p.rfind('/').map(|i| i + 1).unwrap_or(0);
    let name = &p[slash..];
    let lead = name.len() - name.trim_start_matches('.').len();
    match name[lead..].rfind('.') {
        Some(i) => {
            let at = slash + lead + i;
            (p[..at].to_string(), p[at..].to_string())
        }
        None => (p.to_string(), String::new()),
    }
}

/// Python `os.path.abspath` (lexical).
fn abspath(p: &str) -> std::path::PathBuf {
    use std::path::{Component, PathBuf};
    let joined = std::env::current_dir().unwrap_or_default().join(p);
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Wrapbook has no invoice PDF for workers; save the paystub PDF(s) of the payments that paid it.
pub fn download_invoice(wb: &mut Wrapbook, project_id: i64, invoice_id: i64, out_path: &str) -> Result<Value> {
    let inv = get_invoice(wb, project_id, invoice_id, true, 10)?;
    let payment_ids: Vec<i64> = inv["payment_ids"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
    if payment_ids.is_empty() {
        return Err(err!(
            KIND,
            "Invoice {invoice_id} has no payment yet, so there is no PDF to download \
             (Wrapbook gives workers no invoice PDF, only paystubs)"
        ));
    }
    let (base, ext) = splitext(out_path);
    let ext = if ext.is_empty() { ".pdf".to_string() } else { ext };
    let mut files = Vec::new();
    for pid in &payment_ids {
        let data = wb.get_bytes(&format!("/u/worker/worker_payments/{pid}/paystub.pdf"))?;
        if !data.starts_with(b"%PDF-") {
            return Err(err!(KIND, "Wrapbook did not return a PDF for payment {pid}"));
        }
        let path = if payment_ids.len() == 1 { out_path.to_string() } else { format!("{base}-{pid}{ext}") };
        let abs = abspath(&path);
        if let Some(dir) = abs.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&abs, &data)?;
        files.push(json!({"payment_id": pid, "path": abs.to_string_lossy(), "bytes": data.len()}));
    }
    Ok(json!({"project_id": project_id, "invoice_id": invoice_id, "kind": "paystub", "files": files}))
}

pub fn new_invoice_form(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/submissions/new"), Some("modal_frame"))?;
    let mut d = parse_new_invoice_form(&html);
    d["project_id"] = json!(project_id);
    Ok(d)
}

/// Look for any PCard surface: nav links on the worker pages, then the likely routes.
pub fn pcard_status(wb: &mut Wrapbook) -> Result<Value> {
    let mut links: Vec<Value> = Vec::new();
    for path in ["/u/projects", "/u/worker"] {
        if let Value::Array(a) = pcard_links(&wb.get_html(path, None)?) {
            links.extend(a);
        }
    }
    let mut probed = Map::new();
    let http = h::re(r"HTTP (\d+)");
    for path in PCARD_PROBES {
        match wb.get_html(path, None) {
            Ok(_) => {
                probed.insert(path.into(), json!(200));
            }
            Err(e) => match http.captures(&e.message) {
                Some(m) => {
                    probed.insert(path.into(), json!(m[1].parse::<i64>().unwrap_or(0)));
                }
                None => return Err(e),
            },
        }
    }
    let available = !links.is_empty() || probed.values().any(|v| v == &json!(200));
    Ok(json!({
        "available": available, "links": links, "probed": probed,
        "message": if available { "PCard pages found" } else {
            "No PCard on this Wrapbook account: no PCard link in the worker navigation and no worker PCard route."
        },
    }))
}

// ── writes (dry run unless apply=true) ───────────────────────────────────

// The modal buttons sit in a hidden <dialog>, and "Cancel" is also type=submit, so
// submit through the named button with requestSubmit (only ever reached with apply=true).
const JS_REQUEST_SUBMIT: &str = r##"([sel, btn]) => { const f = document.querySelector(sel);
  const b = f.querySelector(btn); if (!b) throw new Error('submit button not found: ' + btn);
  f.requestSubmit(b); }"##;

/// Start a contractor's weekly invoice (Wrapbook's 'New timecard' modal). Dry run unless apply=true.
pub fn create_invoice(wb: &mut Wrapbook, project_id: i64, start_date: &str, apply: bool) -> Result<Value> {
    let hd = project_header(wb, project_id)?;
    if hd["invoice_based"] != json!(true) {
        return Err(err!(
            KIND,
            "Project {project_id} is not invoice-based (rate: {}); use `week new` to start a timecard",
            pystr(&hd["rate"])
        ));
    }
    let action = format!("/u/projects/{project_id}/submissions");
    let sel = format!(r#"form[action="{action}"]"#);
    let mut tab = wb.tab(&format!("/u/projects/{project_id}/submissions/new"))?;
    if tab.count(&sel)? == 0 {
        return Err(err!(KIND, "New-invoice form not found on this project"));
    }
    let select = format!(r#"{sel} select[name="start_date"]"#);
    let options = tab.eval(
        "s => { const el = document.querySelector(s); if (!el) throw new Error('start_date select not found'); \
         return [...el.options].filter(o => o.value).map(o => [o.value, o.text.trim()]); }",
        json!(select),
    )?;
    let opts: Vec<(String, String)> = options
        .as_array()
        .map(|a| {
            a.iter()
                .map(|o| (o[0].as_str().unwrap_or("").to_string(), o[1].as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !opts.iter().any(|(v, _)| v == start_date) {
        return Err(err!(
            KIND,
            "Week starting {start_date} is not open. Open weeks: {}",
            opts.iter().map(|(v, t)| format!("{v} (ending {t})")).collect::<Vec<_>>().join(", ")
        ));
    }
    tab.select_option(&select, start_date)?;
    let week_ending = opts.iter().rev().find(|(v, _)| v == start_date).map(|(_, t)| t.clone()).unwrap_or_default();
    let form_data = tab.form_data(&sel)?;
    let mut result = json!({"project_id": project_id, "action": action, "method": "POST",
                            "start_date": start_date, "week_ending": week_ending,
                            "options": options, "form_data": form_data, "applied": false});
    if apply {
        // Turbo may update the page without a navigation, so wait for the form's response instead.
        let status = tab.act_and_wait_save(
            JS_REQUEST_SUBMIT,
            json!([sel, r#"button[data-tracking-id="timecard.worker-new-create"]"#]),
            &action,
            Duration::from_secs(60),
        )?;
        crate::core::writes::check_save_status(&mut tab, status, "the new invoice")?;
        let url = tab.url()?;
        result["applied"] = json!(true);
        result["after_url"] = json!(url);
        result["invoice_id"] = json!(h::re(r"/submissions/(\d+)").captures(&url).and_then(|m| m[1].parse::<i64>().ok()));
    }
    Ok(result)
}

/// Offline email check done before any browser work (`_EMAIL_RE.match`).
pub fn check_agent_email(agent_email: &str) -> Result<()> {
    if !h::re(r"^[^@\s]+@[^@\s]+\.[^@\s]+$").is_match(agent_email) {
        return Err(err!(KIND, "Not an email address: {}", crate::core::account::pyrepr_str(agent_email)));
    }
    Ok(())
}

/// Fill 'Request to add agent'. Dry run unless apply=true (which notifies the production).
pub fn request_agent(wb: &mut Wrapbook, project_id: i64, agent_email: &str, apply: bool) -> Result<Value> {
    check_agent_email(agent_email)?;
    let hd = project_header(wb, project_id)?;
    let Some(path) = hd["agent_request_path"].as_str().filter(|p| !p.is_empty()).map(str::to_string) else {
        return Err(err!(
            KIND,
            "Project {project_id} offers no 'Request to add an agent' action{}",
            if hd["has_agent"] == json!(true) { " (this deal already has an agent)" } else { "" }
        ));
    };
    let action = format!("/u/projects/{project_id}/representation_request");
    let sel = format!(r#"form[action="{action}"]"#);
    let mut tab = wb.tab(&path)?;
    if tab.count(&sel)? == 0 {
        return Err(err!(KIND, "Agent request form not found"));
    }
    // The modal's <dialog> stays hidden when the route is opened as a page, so set the
    // value through the DOM (as Turbo would leave it) and use the browser's own validation.
    let valid = tab.eval(
        "([s, v]) => { const el = document.querySelector(s); if (!el) throw new Error('agent email field not found'); \
         el.value = v; el.dispatchEvent(new Event('input', {bubbles: true})); \
         el.dispatchEvent(new Event('change', {bubbles: true})); return el.checkValidity(); }",
        json!([format!(r#"{sel} [name="representation_request[agent_email]"]"#), agent_email]),
    )?;
    if valid != json!(true) {
        return Err(err!(
            KIND,
            "Wrapbook's form rejects {} as an email",
            crate::core::account::pyrepr_str(agent_email)
        ));
    }
    let form_data = tab.form_data(&sel)?;
    let mut result = json!({"project_id": project_id, "project": hd["name"], "action": action, "method": "POST",
                            "form_data": form_data, "applied": false});
    if apply {
        let status = tab.act_and_wait_save(
            JS_REQUEST_SUBMIT,
            json!([sel, r#"button[type=submit]:not([data-action*="close"])"#]),
            &action,
            Duration::from_secs(60),
        )?;
        crate::core::writes::check_save_status(&mut tab, status, "the agent request")?;
        let url = tab.url()?;
        result["applied"] = json!(true);
        result["after_url"] = json!(url);
    }
    Ok(result)
}
