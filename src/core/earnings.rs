//! Earnings, paystub detail and year-to-date reporting (read-only).
//! Port of wrapbook_cli/core/earnings.py (errors use kind "EarningsError").
//!
//! Wrapbook's paystub HTML view (`/u/worker/worker_payments/<id>/paystub`) shows a header table
//! (Net pay, Check date, Status), address cards, and tables under h2 headings: Earnings,
//! Deductions, Summary, Payments, Linked items. The HTML gives only one "Gross pay" earnings line;
//! `paystub(.., detail=true)` follows the linked timecards and rebuilds the lines from them.
//!
//! Privacy: the worker's own address card is dropped, and bank account numbers are reduced to
//! their last 4 digits.
//!
//! Python's `_retry` for TargetClosedError is gone: each connection owns its tab now.
#![allow(clippy::collapsible_if)]

use crate::backend::Wrapbook;
use crate::core::allowances::abspath;
use crate::core::{parse, status};
use crate::error::{Result, WbError};
use crate::html::{self, attr, has_attr, tag, txt};
use chrono::NaiveDate;
use regex::Regex;
use scraper::ElementRef;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

pub const W9_KIT_THRESHOLD: f64 = 2000.0;
pub const EXPORT_COLUMNS: [&str; 10] =
    ["date", "payment_id", "entity", "project", "kind", "type", "label", "amount", "period_start", "period_end"];

/// Linked-item URL segment -> earnings type.
const ALLOWANCE_KINDS: &[(&str, &str)] = &[
    ("kit-rentals", "kit_rental"),
    ("meal-per-diems", "per_diem"),
    ("mileages", "mileage"),
    ("wardrobes", "wardrobe"),
    ("car-allowances", "car_allowance"),
    ("cell-phone-allowances", "phone_allowance"),
    ("computer-allowances", "computer_allowance"),
    ("living-allowances", "living_allowance"),
    ("meal-allowances", "meal_allowance"),
    ("expenses", "expense"),
];

pub fn eerr(msg: impl Into<String>) -> WbError {
    WbError::new("EarningsError", msg)
}

fn re(p: &str) -> Regex {
    html::re(p)
}

// ── small Python-isms ────────────────────────────────────────────────────

fn null() -> &'static Value {
    static N: Value = Value::Null;
    &N
}

fn g<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(null())
}

fn gf(v: &Value, k: &str) -> Option<f64> {
    g(v, k).as_f64()
}

fn gs<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    g(v, k).as_str()
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `sum()` over terms where `None` is an int 0 and `Some(x)` a float. Returns the sum and
/// whether it is a float (an all-int sum, including the empty one, stays the int 0).
fn py_sum(terms: impl IntoIterator<Item = Option<f64>>) -> (f64, bool) {
    let mut acc = 0.0;
    let mut float = false;
    for x in terms.into_iter().flatten() {
        float = true;
        acc += x;
    }
    (acc, float)
}

/// `round(sum(...), 2)` as JSON (int 0 for an all-int sum) plus the numeric value.
fn round_sum(terms: impl IntoIterator<Item = Option<f64>>) -> (Value, f64) {
    let (s, float) = py_sum(terms);
    if float {
        let r = html::round2(s);
        (json!(r), r)
    } else {
        (json!(0), 0.0)
    }
}

/// `x or 0` as a sum term: None and 0.0 are the int 0.
fn or0(x: Option<f64>) -> Option<f64> {
    x.filter(|v| *v != 0.0)
}

// ── helpers ──────────────────────────────────────────────────────────────

const MONTHS: [&str; 12] =
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const MONTHS_FULL: [&str; 12] = [
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november",
    "december",
];

fn mk_date(y: i32, m: u32, d: u32) -> Option<String> {
    if y < 1 || d < 1 {
        return None;
    }
    NaiveDate::from_ymd_opt(y, m, d).map(|x| x.format("%Y-%m-%d").to_string())
}

/// 'Nov 23, 2026' -> '2026-11-23' (None if it doesn't parse).
pub fn parse_date(s: Option<&str>) -> Option<String> {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| re(r"^([A-Za-z]+) (\d{1,2}), (\d{4})$"));
    static ISO: LazyLock<Regex> = LazyLock::new(|| re(r"^(\d{4})-(\d{1,2})-(\d{1,2})$"));
    static US: LazyLock<Regex> = LazyLock::new(|| re(r"^(\d{1,2})/(\d{1,2})/(\d{4})$"));
    let s = s.filter(|s| !s.is_empty())?;
    let s = html::squash(s);
    if let Some(c) = NAMED.captures(&s) {
        let name = c[1].to_lowercase();
        let m = MONTHS.iter().position(|x| *x == name).or_else(|| MONTHS_FULL.iter().position(|x| *x == name));
        if let Some(m) = m {
            if let Some(d) = mk_date(c[3].parse().ok()?, m as u32 + 1, c[2].parse().ok()?) {
                return Some(d);
            }
        }
    }
    if let Some(c) = ISO.captures(&s) {
        if let Some(d) = mk_date(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?) {
            return Some(d);
        }
    }
    if let Some(c) = US.captures(&s) {
        if let Some(d) = mk_date(c[3].parse().ok()?, c[1].parse().ok()?, c[2].parse().ok()?) {
            return Some(d);
        }
    }
    None
}

/// 'Timecard Nov 8 - 14, 2026' / 'Oct 26 - Nov 1, 2026' / 'Dec 27, 2026 - Jan 2, 2027' -> ISO dates.
pub fn parse_period(label: &str) -> (Option<String>, Option<String>) {
    static R: LazyLock<Regex> = LazyLock::new(|| {
        re(r"([A-Z][a-z]{2,8}) (\d{1,2})(?:, (\d{4}))? ?[-\u{2013}] ?(?:([A-Z][a-z]{2,8}) )?(\d{1,2}), (\d{4})")
    });
    let Some(m) = R.captures(label) else { return (None, None) };
    let (m1, d1) = (&m[1], &m[2]);
    let y1 = m.get(3).map(|x| x.as_str());
    let m2 = m.get(4).map(|x| x.as_str());
    let (d2, y2) = (&m[5], &m[6]);
    let end = parse_date(Some(&format!("{} {d2}, {y2}", m2.unwrap_or(m1))));
    let mut start = parse_date(Some(&format!("{m1} {d1}, {}", y1.unwrap_or(y2))));
    if let (Some(s), Some(e)) = (&start, &end) {
        if s > e && y1.is_none() {
            let y: i64 = y2.parse().unwrap_or(0);
            start = parse_date(Some(&format!("{m1} {d1}, {}", y - 1)));
        }
    }
    (start, end)
}

pub fn classify_deduction(label: &str) -> &'static str {
    static STATE_DIS: LazyLock<Regex> =
        LazyLock::new(|| re(r"\b(sdi|vdi|fli|pfl|pfml|sui|ui|disability|family leave)\b"));
    static LOCAL: LazyLock<Regex> = LazyLock::new(|| re(r"\b(local|city|county|school district)\b"));
    let l = label.to_lowercase();
    if l.contains("federal income") || l.starts_with("fit") {
        return "federal_income_tax";
    }
    if l.contains("social security") || l.contains("oasdi") {
        return "social_security";
    }
    if l.contains("medicare") {
        return "medicare";
    }
    if STATE_DIS.is_match(&l) {
        return "state_disability";
    }
    if l.contains("state") && l.contains("tax") {
        return "state_income_tax";
    }
    if LOCAL.is_match(&l) {
        return "local_tax";
    }
    if l.contains("tax") || l.contains("fica") {
        return "other_tax";
    }
    "deduction"
}

fn mask_account(text: &str) -> (String, Option<String>) {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"[Xx*\u{2022}]{2,}\s*(\d{2,})"));
    let Some(m) = R.captures(text) else { return (text.to_string(), None) };
    let digits = &m[1];
    let last4: String = digits.chars().skip(digits.chars().count().saturating_sub(4)).collect();
    (text.replace(&m[0], &format!("****{last4}")), Some(last4))
}

fn slug(s: Option<&str>, n: usize) -> String {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"[^A-Za-z0-9]+"));
    let s = s.filter(|s| !s.is_empty()).unwrap_or("unknown");
    let s = R.replace_all(s, "-").trim_matches('-').to_string();
    let cut: String = s.chars().take(n).collect();
    let cut = cut.trim_end_matches('-');
    if cut.is_empty() { "unknown".into() } else { cut.to_string() }
}

// ── paystub HTML ─────────────────────────────────────────────────────────

fn section_tables<'a>(doc: &'a scraper::Html) -> HashMap<String, ElementRef<'a>> {
    let mut out = HashMap::new();
    for h2 in html::find_all(doc.root_element(), &["h2"]) {
        let title = txt(h2);
        if ["Earnings", "Deductions", "Summary", "Payments", "Linked items"].contains(&title.as_str()) {
            if let Some(t) = html::find_next(doc, h2, "table") {
                out.insert(title, t);
            }
        }
    }
    out
}

fn two_col<'a>(table: ElementRef<'a>) -> Vec<(String, String, ElementRef<'a>)> {
    let mut rows = Vec::new();
    for tr in html::find_all(table, &["tr"]) {
        let tds = html::find_all(tr, &["td"]);
        if tds.len() >= 2 {
            rows.push((txt(tds[0]), txt(tds[tds.len() - 1]), tds[0]));
        }
    }
    rows
}

fn card(doc: &scraper::Html, title: &str) -> Option<Vec<String>> {
    for c in html::doc_select(doc, ".card-paystub") {
        if let Some(h) = html::find(c, &["h2", "h3"]) {
            if txt(h) == title {
                let addr = html::find(c, &["address"]).unwrap_or(c);
                let lines = html::stripped_strings(addr).iter().map(|x| html::squash(x)).filter(|x| !x.is_empty()).collect();
                return Some(lines);
            }
        }
    }
    None
}

fn money_opt(v: Option<&str>) -> Option<f64> {
    html::money(v)
}

/// Parse the paystub HTML view into a structured, privacy-masked breakdown.
pub fn parse_paystub(html_text: &str) -> Value {
    static PAY_DATE: LazyLock<Regex> = LazyLock::new(|| re(r"on ([A-Z][a-z]{2} \d{1,2}, \d{4})"));
    static LINK: LazyLock<Regex> = LazyLock::new(|| re(r"/u/projects/(\d+)/([a-z-]+)/(\d+)"));
    static PDF: LazyLock<Regex> = LazyLock::new(|| re(r"/paystub\.pdf$"));

    let doc = html::soup(html_text);
    let (mut net_pay, mut check_date, mut check_date_iso, mut status): (Option<f64>, Option<String>, Option<String>, Option<String>) =
        (None, None, None, None);
    if let Some(head) = html::doc_select_one(&doc, "table.table-simple") {
        let (headers, rows) = html::table_rows(head);
        if let Some(first) = rows.first() {
            let cells: Vec<String> = html::tds(*first).into_iter().map(txt).collect();
            let row = html::zip_row(&headers, &cells);
            net_pay = money_opt(html::get(&row, "Net pay"));
            check_date = html::get(&row, "Check date").map(str::to_string);
            check_date_iso = parse_date(html::get(&row, "Check date"));
            status = html::get(&row, "Status").map(str::to_string);
        }
    }
    let (mut entity, mut entity_address, mut payroll_employer) = (None, None, None);
    if let Some(ce) = card(&doc, "Controlling employer").filter(|c| !c.is_empty()) {
        entity = Some(ce[0].clone());
        let addr = ce[1..].join(", ");
        entity_address = if addr.is_empty() { None } else { Some(addr) };
    }
    if let Some(pe) = card(&doc, "Payroll employer").filter(|c| !c.is_empty()) {
        payroll_employer = Some(pe[0].clone());
    }
    let joined = |title: &str| card(&doc, title).filter(|c| !c.is_empty()).map(|c| c.join(" "));
    let project = joined("Project");
    let classification = joined("Worker classification");
    let job_title = joined("Job title");

    let sec = section_tables(&doc);
    let mut earnings: Vec<Value> = Vec::new();
    if let Some(t) = sec.get("Earnings") {
        for (l, v, _) in two_col(*t) {
            earnings.push(json!({"label": l, "amount": money_opt(Some(&v))}));
        }
    }
    let mut total_ded_line: Option<f64> = None;
    let mut deductions: Vec<(String, f64, &'static str, bool)> = Vec::new();
    if let Some(t) = sec.get("Deductions") {
        for (l, v, _) in two_col(*t) {
            if l.to_lowercase().starts_with("total deductions") {
                total_ded_line = money_opt(Some(&v));
                continue;
            }
            let cat = classify_deduction(&l);
            let amt = money_opt(Some(&v)).filter(|x| *x != 0.0).unwrap_or(0.0);
            deductions.push((l, amt, cat, cat != "deduction"));
        }
    }
    let (taxes_json, taxes) = round_sum(deductions.iter().filter(|d| d.3).map(|d| Some(d.1)));
    let (other_json, other) = round_sum(deductions.iter().filter(|d| !d.3).map(|d| Some(d.1)));
    let (mut gross, mut total_deductions, mut net): (Option<f64>, Option<f64>, Option<f64>) = (None, None, None);
    if let Some(t) = sec.get("Summary") {
        let mut summ: HashMap<String, Option<f64>> = HashMap::new();
        for (l, v, _) in two_col(*t) {
            summ.insert(l.to_lowercase(), money_opt(Some(&v)));
        }
        gross = summ.get("gross pay").copied().flatten();
        total_deductions = summ.get("total deductions").copied().flatten();
        net = summ.get("net pay").copied().flatten();
    }
    if total_deductions.is_none() {
        total_deductions = total_ded_line;
    }
    if net.is_none() {
        net = net_pay;
    }
    if gross.is_none() && !earnings.is_empty() {
        gross = earnings
            .iter()
            .find(|e| gs(e, "label").is_some_and(|l| l.to_lowercase() == "gross pay"))
            .and_then(|e| gf(e, "amount"));
    }
    let unitemized = html::round2(total_deductions.unwrap_or(0.0) - taxes - other);

    let mut payments: Vec<Value> = Vec::new();
    if let Some(t) = sec.get("Payments") {
        let (headers, rows) = html::table_rows(*t);
        for tr in rows {
            let cells: Vec<String> = html::tds(tr).into_iter().map(txt).collect();
            let row = html::zip_row(&headers, &cells);
            let (st, last4) = mask_account(html::get(&row, "Status").unwrap_or(""));
            let dm = PAY_DATE.captures(&st);
            payments.push(json!({
                "method": html::get(&row, "Paid via"),
                "status": if st.is_empty() { None } else { Some(st.clone()) },
                "account_last4": last4,
                "amount": money_opt(html::get(&row, "Amount")),
                "deposited_on": dm.and_then(|d| parse_date(Some(&d[1]))),
            }));
        }
    }

    // (label, amount, type, href, project_id, item_id, start, end)
    let mut linked: Vec<Value> = Vec::new();
    if let Some(t) = sec.get("Linked items") {
        for (l, v, td) in two_col(*t) {
            let a = html::find_by(td, |e| tag(e) == "a" && has_attr(e, "href"));
            let href = a.and_then(|a| attr(a, "href"));
            let m = LINK.captures(href.unwrap_or(""));
            let seg = m.as_ref().map(|m| m[2].to_string());
            let kind = if matches!(seg.as_deref(), Some("timecards") | Some("submissions"))
                || l.to_lowercase().starts_with("timecard")
            {
                "wages"
            } else {
                ALLOWANCE_KINDS
                    .iter()
                    .find(|(s, _)| Some(*s) == seg.as_deref())
                    .map(|(_, k)| *k)
                    .unwrap_or("allowance")
            };
            let (start, end) = if kind == "wages" { parse_period(&l) } else { (None, None) };
            linked.push(json!({
                "label": l, "amount": money_opt(Some(&v)), "type": kind, "href": href,
                "project_id": m.as_ref().and_then(|m| m[1].parse::<i64>().ok()),
                "item_id": m.as_ref().and_then(|m| m[3].parse::<i64>().ok()),
                "period_start": start, "period_end": end,
            }));
        }
    }
    let starts: Vec<String> = linked.iter().filter_map(|i| gs(i, "period_start").map(str::to_string)).collect();
    let ends: Vec<String> = linked.iter().filter_map(|i| gs(i, "period_end").map(str::to_string)).collect();
    let pdf = html::find_attr_re(doc.root_element(), "a", "href", &PDF).and_then(|a| attr(a, "href"));
    let (kit_json, _) = round_sum(
        linked.iter().filter(|i| gs(i, "type") == Some("kit_rental")).map(|i| or0(gf(i, "amount"))),
    );
    let (allow_json, _) =
        round_sum(linked.iter().filter(|i| gs(i, "type") != Some("wages")).map(|i| or0(gf(i, "amount"))));

    let ded_json: Vec<Value> = deductions
        .iter()
        .map(|d| json!({"label": d.0, "amount": d.1, "category": d.2, "is_tax": d.3}))
        .collect();
    let mut out = Map::new();
    out.insert("net_pay".into(), json!(net_pay));
    out.insert("check_date".into(), json!(check_date));
    out.insert("check_date_iso".into(), json!(check_date_iso));
    out.insert("status".into(), json!(status));
    out.insert("entity".into(), json!(entity));
    out.insert("entity_address".into(), json!(entity_address));
    out.insert("payroll_employer".into(), json!(payroll_employer));
    out.insert("project".into(), json!(project));
    out.insert("classification".into(), json!(classification));
    out.insert("job_title".into(), json!(job_title));
    out.insert("earnings".into(), Value::Array(earnings));
    out.insert("deductions".into(), Value::Array(ded_json));
    out.insert("taxes_total".into(), taxes_json);
    out.insert("other_deductions_total".into(), other_json);
    out.insert("gross".into(), json!(gross));
    out.insert("total_deductions".into(), json!(total_deductions));
    out.insert("net".into(), json!(net));
    out.insert("payments".into(), Value::Array(payments));
    out.insert("linked_items".into(), Value::Array(linked));
    out.insert("period_start".into(), json!(starts.iter().min()));
    out.insert("period_end".into(), json!(ends.iter().max()));
    out.insert("pdf".into(), json!(pdf));
    out.insert("ytd".into(), Value::Null);
    out.insert("unitemized_deductions".into(), json!(unitemized));
    out.insert("kit_total".into(), kit_json);
    out.insert("allowances_total".into(), allow_json);
    let mut v = Value::Object(out);
    let check = reconcile(&v);
    v["check"] = check;
    v
}

/// Does net = gross - deductions, and do linked items add up to gross?
fn reconcile(st: &Value) -> Value {
    let gross = gf(st, "gross");
    let ded = or0(gf(st, "total_deductions")).unwrap_or(0.0);
    let net = gf(st, "net");
    let items = g(st, "linked_items").as_array().map(Vec::as_slice).unwrap_or_default();
    let (linked_json, linked) = round_sum(items.iter().map(|i| or0(gf(i, "amount"))));
    json!({
        "net_matches": match (gross, net) { (Some(gr), Some(n)) => Some((gr - ded - n).abs() <= 0.02), _ => None },
        "linked_items_total": linked_json,
        "linked_matches_gross": match gross {
            Some(gr) if !items.is_empty() => Some((linked - gr).abs() <= 0.02),
            _ => None,
        },
    })
}

// ── detail from linked timecards / allowances ─────────────────────────────

/// Per-day wage items from a timecard read view, keeping every rate row.
///
/// Overtime can have several rows in one item (1.5x and 2x), one `p.timecard-summary__item-data`
/// each; `parse::parse_timecard` keeps only the first, so this reads them all.
/// -> [{"day", "gross", "items": [[title, [data...]], ...]}]
pub fn parse_timecard_wages(html_text: &str) -> Value {
    let doc = html::soup(html_text);
    let mut days = Vec::new();
    for blk in html::doc_select(&doc, "div.timecard-summary") {
        let mut items = Vec::new();
        for item in html::select(blk, ".timecard-summary__item") {
            let title = html::txt_opt(html::select_one(item, ".timecard-summary__item-title"));
            let datas: Vec<String> = html::select(item, ".timecard-summary__item-data").into_iter().map(txt).collect();
            items.push(json!([title, datas]));
        }
        days.push(json!({
            "day": html::txt_opt(html::select_one(blk, ".timecard-summary__title")),
            "gross": money_opt(Some(&html::txt_opt(html::select_one(blk, ".timecard-summary__gross-wages-amt")))),
            "items": items,
        }));
    }
    Value::Array(days)
}

const NON_PAY_ITEMS: [&str; 4] = ["Time Worked", "Time Recognized", "Work Location", "Rate"];

type WageKey = (String, String, Option<Option<String>>);

/// Aggregate per-day wage rows into regular / overtime (per multiplier) / meal penalty / other lines.
pub fn wage_lines(days: &Value) -> Value {
    static SEG: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^\$([\d,]+\.\d{2})\s*\u{2022}\s*(?:([\d.]+)\s*hrs?)?\s*(?:(\d+)\s*m)?\s*@\s*\$([\d,.]+)/h(?:\s*\(([\d.]+)x\))?")
    });
    struct Line {
        typ: String,
        label: String,
        amount: f64,
        hours: Option<f64>,
        rate: Option<f64>,
    }
    let mut agg: Vec<(WageKey, Line)> = Vec::new();
    let mut add = |key: WageKey, label: String, typ: &str, amount: Option<f64>, hours: Option<f64>, rate: Option<f64>| {
        let idx = match agg.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                agg.push((key, Line { typ: typ.into(), label, amount: 0.0, hours: None, rate }));
                agg.len() - 1
            }
        };
        let e = &mut agg[idx].1;
        e.amount = html::round2(e.amount + amount.unwrap_or(0.0));
        if let Some(h) = hours {
            e.hours = Some(html::round_n(e.hours.unwrap_or(0.0) + h, 4));
        }
    };
    for d in days.as_array().map(Vec::as_slice).unwrap_or_default() {
        for it in g(d, "items").as_array().map(Vec::as_slice).unwrap_or_default() {
            let title = it[0].as_str().unwrap_or("");
            if NON_PAY_ITEMS.contains(&title) {
                continue;
            }
            let typ = match title {
                "Standard Wages" => "regular",
                "Overtime Wages" => "overtime",
                "Meal Penalties" => "meal_penalty",
                _ => "other_wages",
            };
            for v in it[1].as_array().map(Vec::as_slice).unwrap_or_default() {
                let v = v.as_str().unwrap_or("").replace('\u{a0}', " ");
                let Some(m) = SEG.captures(&v) else {
                    if !v.contains('$') {
                        continue;
                    }
                    let label = match typ {
                        "regular" => "Regular",
                        "overtime" => "Overtime",
                        "meal_penalty" => "Meal penalties",
                        _ => title,
                    };
                    add((typ.into(), title.into(), None), label.into(), typ, money_opt(Some(&v)), None, None);
                    continue;
                };
                let amt: f64 = m[1].replace(',', "").parse().unwrap_or(0.0);
                let hrs = m.get(2).map(|x| x.as_str().parse::<f64>().unwrap_or(0.0)).unwrap_or(0.0)
                    + m.get(3).map(|x| x.as_str().parse::<i64>().unwrap_or(0)).unwrap_or(0) as f64 / 60.0;
                let rate: f64 = m[4].replace(',', "").parse().unwrap_or(0.0);
                let mult = m.get(5).map(|x| x.as_str().to_string());
                let label = match typ {
                    "regular" => "Regular".to_string(),
                    "overtime" => match &mult {
                        Some(x) => format!("Overtime {x}x"),
                        None => "Overtime".into(),
                    },
                    _ => title.to_string(),
                };
                add((typ.into(), title.into(), Some(mult)), label, typ, Some(amt), Some(hrs), Some(rate));
            }
        }
    }
    Value::Array(
        agg.into_iter()
            .map(|(_, e)| json!({"type": e.typ, "label": e.label, "amount": e.amount, "hours": e.hours, "rate": e.rate}))
            .collect(),
    )
}

/// Fetches a Wrapbook page: (path, turbo frame) -> HTML.
pub type Fetch<'a> = dyn FnMut(&str, Option<&str>) -> Result<String> + 'a;

/// Rebuild the earnings lines of a parsed stub from its linked timecards/allowances.
pub fn detail_with(fetch: &mut Fetch<'_>, st: &mut Value) -> Result<()> {
    let mut lines: Vec<Value> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let linked = g(st, "linked_items").as_array().cloned().unwrap_or_default();
    for li in &linked {
        let typ = gs(li, "type").unwrap_or("");
        if typ == "wages" && gs(li, "href").is_some_and(|h| !h.is_empty()) {
            let wl = wage_lines(&parse_timecard_wages(&fetch(gs(li, "href").unwrap(), None)?));
            let mut wl_items = wl.as_array().cloned().unwrap_or_default();
            let (_, total) = round_sum(wl_items.iter().map(|x| Some(gf(x, "amount").unwrap_or(0.0))));
            let total = if wl_items.is_empty() { 0.0 } else { total };
            if !wl_items.is_empty() && gf(li, "amount").is_some_and(|a| (total - a).abs() <= 0.02) {
                for x in wl_items.iter_mut() {
                    let o = x.as_object_mut().unwrap();
                    o.insert("source".into(), g(li, "label").clone());
                    o.insert("period_start".into(), g(li, "period_start").clone());
                    o.insert("period_end".into(), g(li, "period_end").clone());
                }
                lines.extend(wl_items);
                continue;
            }
            notes.push(format!(
                "{}: timecard wages don't add up to the paid amount (partial or corrected payment), kept as one wages line",
                gs(li, "label").unwrap_or("")
            ));
            lines.push(json!({"type": "wages", "label": g(li, "label"), "amount": g(li, "amount"),
                              "source": g(li, "label"), "period_start": g(li, "period_start"),
                              "period_end": g(li, "period_end")}));
        } else if typ != "wages" && truthy(g(li, "project_id")) && truthy(g(li, "item_id")) && typ == "kit_rental" {
            let html_text = fetch(
                &format!("/u/projects/{}/kit-rentals/{}", g(li, "project_id"), g(li, "item_id")),
                Some("modal_frame"),
            )?;
            let kr = parse::parse_kit_rental(&html_text);
            lines.push(json!({"type": "kit_rental", "label": "Kit/box fee", "amount": g(li, "amount"),
                              "daily_amount": g(&kr, "daily_amount"), "date": g(&kr, "date"),
                              "status": g(&kr, "status"), "source": g(li, "label")}));
        } else {
            lines.push(json!({"type": g(li, "type"), "label": g(li, "label"), "amount": g(li, "amount"),
                              "source": g(li, "label")}));
        }
    }
    let matches = match gf(st, "gross") {
        Some(gr) if !lines.is_empty() => {
            let (_, s) = round_sum(lines.iter().map(|x| or0(gf(x, "amount"))));
            Some((s - gr).abs() <= 0.02)
        }
        _ => None,
    };
    st["earnings_detail"] = Value::Array(lines);
    st["detail_notes"] = json!(notes);
    st["check"]["detail_matches_gross"] = json!(matches);
    Ok(())
}

fn detail(wbk: &mut Wrapbook, st: &mut Value) -> Result<()> {
    detail_with(&mut |p, f| wbk.get_html(p, f), st)
}

pub fn paystub(wbk: &mut Wrapbook, payment_id: i64, with_detail: bool) -> Result<Value> {
    let mut st = parse_paystub(&wbk.get_html(&format!("/u/worker/worker_payments/{payment_id}/paystub"), None)?);
    st["payment_id"] = json!(payment_id);
    if g(&st, "net").is_null() && g(&st, "gross").is_null() {
        return Err(eerr(format!("Payment {payment_id} has no paystub breakdown (is the id right?)")));
    }
    if with_detail {
        detail(wbk, &mut st)?;
    }
    Ok(st)
}

// ── all payments / year summary ──────────────────────────────────────────

pub fn total_pages(html_text: &str) -> Option<i64> {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r#"data-wb--pagination--component-total-pages-value="(\d+)""#));
    R.captures(html_text).and_then(|m| m[1].parse().ok())
}

/// Every payment in /u/worker/payments, across all pages, with an ISO issued date.
pub fn all_payments(wbk: &mut Wrapbook, max_pages: usize) -> Result<Vec<Value>> {
    let first = wbk.get_html("/u/worker/payments", None)?;
    let mut out: Vec<Value> = Vec::new();
    match total_pages(&first).filter(|p| *p != 0) {
        Some(pages) => {
            let mut seen: HashSet<Option<i64>> = HashSet::new();
            for n in 1..=(pages as usize).min(max_pages) {
                let html_text = if n == 1 { first.clone() } else { wbk.get_html(&format!("/u/worker/payments?page={n}"), None)? };
                let parsed = parse::parse_payments(&html_text);
                for r in parsed.as_array().cloned().unwrap_or_default() {
                    if seen.insert(g(&r, "id").as_i64()) {
                        out.push(r);
                    }
                }
            }
        }
        None => {
            let v = status::payments(wbk, None, max_pages)?;
            out = v.as_array().cloned().unwrap_or_default();
        }
    }
    for r in out.iter_mut() {
        let iso = parse_date(gs(r, "issued"));
        r["issued_iso"] = json!(iso);
    }
    Ok(out)
}

pub fn payments_for_year(payments: &[Value], year: i64) -> Vec<Value> {
    let prefix = format!("{year}-");
    payments.iter().filter(|p| gs(p, "issued_iso").unwrap_or("").starts_with(&prefix)).cloned().collect()
}

#[derive(Default)]
struct Bucket {
    payments: i64,
    gross: f64,
    taxes: f64,
    deductions: f64,
    total_deductions: f64,
    net: f64,
    wages: f64,
    kit_rentals: f64,
    other_allowances: f64,
    by_tax: BTreeMap<String, f64>,
}

impl Bucket {
    fn add(&mut self, st: &Value) {
        self.payments += 1;
        self.gross += gf(st, "gross").unwrap_or(0.0);
        self.taxes += gf(st, "taxes_total").unwrap_or(0.0);
        self.deductions += gf(st, "other_deductions_total").unwrap_or(0.0);
        self.total_deductions += gf(st, "total_deductions").unwrap_or(0.0);
        self.net += gf(st, "net").unwrap_or(0.0);
        for li in g(st, "linked_items").as_array().map(Vec::as_slice).unwrap_or_default() {
            let amt = gf(li, "amount").unwrap_or(0.0);
            match gs(li, "type") {
                Some("wages") => self.wages += amt,
                Some("kit_rental") => self.kit_rentals += amt,
                _ => self.other_allowances += amt,
            }
        }
        for d in g(st, "deductions").as_array().map(Vec::as_slice).unwrap_or_default() {
            *self.by_tax.entry(gs(d, "category").unwrap_or("").to_string()).or_insert(0.0) += gf(d, "amount").unwrap_or(0.0);
        }
        if let Some(u) = gf(st, "unitemized_deductions").filter(|u| *u != 0.0) {
            *self.by_tax.entry("unitemized".into()).or_insert(0.0) += u;
        }
    }

    /// Rounded fields appended to `m` in Python's key order.
    fn put(&self, m: &mut Map<String, Value>) {
        m.insert("payments".into(), json!(self.payments));
        for (k, v) in [
            ("gross", self.gross), ("taxes", self.taxes), ("deductions", self.deductions),
            ("total_deductions", self.total_deductions), ("net", self.net), ("wages", self.wages),
            ("kit_rentals", self.kit_rentals), ("other_allowances", self.other_allowances),
        ] {
            m.insert(k.into(), json!(html::round2(v)));
        }
        let by: Map<String, Value> = self.by_tax.iter().map(|(k, v)| (k.clone(), json!(html::round2(*v)))).collect();
        m.insert("by_tax".into(), Value::Object(by));
    }
}

/// Pure: roll parsed stubs (each with payment_id/entity/project) up by entity and project.
pub fn summarize(stubs: &[Value], year: i64) -> Value {
    struct Ent {
        name: String,
        b: Bucket,
        projects: Vec<(String, Value, Bucket)>,
    }
    let mut total = Bucket::default();
    let mut ents: Vec<Ent> = Vec::new();
    for st in stubs {
        let name = gs(st, "entity").filter(|s| !s.is_empty()).unwrap_or("(unknown entity)").to_string();
        let i = match ents.iter().position(|e| e.name == name) {
            Some(i) => i,
            None => {
                ents.push(Ent { name, b: Bucket::default(), projects: Vec::new() });
                ents.len() - 1
            }
        };
        let pname = gs(st, "project").filter(|s| !s.is_empty()).unwrap_or("(unknown project)").to_string();
        let e = &mut ents[i];
        let pi = match e.projects.iter().position(|p| p.0 == pname) {
            Some(i) => i,
            None => {
                e.projects.push((pname, g(st, "project").clone(), Bucket::default()));
                e.projects.len() - 1
            }
        };
        total.add(st);
        e.b.add(st);
        e.projects[pi].2.add(st);
    }
    // sorted(..., key=-gross): stable, on the unrounded totals.
    ents.sort_by(|a, b| (-a.b.gross).partial_cmp(&(-b.b.gross)).unwrap_or(std::cmp::Ordering::Equal));
    let mut entities: Vec<Value> = Vec::new();
    let mut w9: Vec<String> = Vec::new();
    for mut e in ents {
        e.projects.sort_by(|a, b| (-a.2.gross).partial_cmp(&(-b.2.gross)).unwrap_or(std::cmp::Ordering::Equal));
        let projects: Vec<Value> = e
            .projects
            .iter()
            .map(|(_, pv, b)| {
                let mut m = Map::new();
                m.insert("project".into(), pv.clone());
                b.put(&mut m);
                Value::Object(m)
            })
            .collect();
        let mut m = Map::new();
        m.insert("entity".into(), json!(e.name));
        e.b.put(&mut m);
        m.insert("projects".into(), Value::Array(projects));
        let flag = html::round2(e.b.kit_rentals) >= W9_KIT_THRESHOLD;
        m.insert("w9_1099_misc".into(), json!(flag));
        if flag {
            w9.push(e.name.clone());
        }
        entities.push(Value::Object(m));
    }
    let mut totals = Map::new();
    total.put(&mut totals);
    let unreconciled: Vec<Value> = stubs
        .iter()
        .filter(|st| g(g(st, "check"), "net_matches") == &json!(false))
        .map(|st| g(st, "payment_id").clone())
        .collect();
    json!({
        "year": year,
        "totals": totals,
        "entities": entities,
        "w9_1099_misc_entities": w9,
        "w9_threshold": W9_KIT_THRESHOLD,
        "unreconciled": unreconciled,
    })
}

pub fn year_stubs(wbk: &mut Wrapbook, year: i64, with_detail: bool, payments: Option<&[Value]>) -> Result<Vec<Value>> {
    let owned;
    let all: &[Value] = match payments {
        Some(p) => p,
        None => {
            owned = all_payments(wbk, 500)?;
            &owned
        }
    };
    let mut stubs = Vec::new();
    for p in payments_for_year(all, year) {
        let mut st = paystub(wbk, g(&p, "id").as_i64().unwrap_or(0), with_detail)?;
        if !truthy(g(&st, "entity")) {
            st["entity"] = g(&p, "entity").clone();
        }
        if !truthy(g(&st, "project")) {
            st["project"] = g(&p, "project").clone();
        }
        st["issued_iso"] = g(&p, "issued_iso").clone();
        st["list_net_pay"] = g(&p, "net_pay").clone();
        stubs.push(st);
    }
    Ok(stubs)
}

pub fn earnings_summary(wbk: &mut Wrapbook, year: i64) -> Result<Value> {
    let pays = all_payments(wbk, 500)?;
    let stubs = year_stubs(wbk, year, false, Some(&pays))?;
    let mut out = summarize(&stubs, year);
    let in_year = payments_for_year(&pays, year);
    let (net_json, net) = round_sum(in_year.iter().map(|p| Some(gf(p, "net_pay").unwrap_or(0.0))));
    out["payments_list_net"] = net_json;
    out["payments_list_count"] = json!(in_year.len());
    let totals_net = gf(g(&out, "totals"), "net").unwrap_or(0.0);
    out["matches_payments_list"] = json!((net - totals_net).abs() <= 0.01);
    Ok(out)
}

// ── accounting export ─────────────────────────────────────────────────────

/// One row per paystub line. Income is positive, withholdings negative, so a stub's rows sum to net.
pub fn export_rows(stubs: &[Value]) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    for st in stubs {
        let date = if truthy(g(st, "check_date_iso")) { g(st, "check_date_iso") } else { g(st, "issued_iso") };
        let base = |kind: &str, typ: &Value, label: &Value, amount: f64, ps: &Value, pe: &Value| {
            json!({"date": date, "payment_id": g(st, "payment_id"), "entity": g(st, "entity"),
                   "project": g(st, "project"), "kind": kind, "type": typ, "label": label,
                   "amount": amount, "period_start": ps, "period_end": pe})
        };
        let mut income: Option<Vec<Value>> = st.get("earnings_detail").and_then(|v| v.as_array().cloned());
        if income.is_none() {
            let linked = g(st, "linked_items").as_array().map(Vec::as_slice).unwrap_or_default();
            let mut inc: Vec<Value> = linked
                .iter()
                .map(|li| {
                    json!({"type": g(li, "type"), "label": g(li, "label"), "amount": g(li, "amount"),
                           "period_start": g(li, "period_start"), "period_end": g(li, "period_end")})
                })
                .collect();
            if inc.is_empty() || g(g(st, "check"), "linked_matches_gross") == &json!(false) {
                inc = vec![json!({"type": "gross", "label": "Gross pay", "amount": g(st, "gross")})];
            }
            income = Some(inc);
        }
        for x in income.unwrap() {
            let amt = html::round2(gf(&x, "amount").unwrap_or(0.0));
            rows.push(base("earning", g(&x, "type"), g(&x, "label"), amt, g(&x, "period_start"), g(&x, "period_end")));
        }
        for d in g(st, "deductions").as_array().map(Vec::as_slice).unwrap_or_default() {
            let kind = if truthy(g(d, "is_tax")) { "tax" } else { "deduction" };
            rows.push(base(
                kind, g(d, "category"), g(d, "label"), -html::round2(gf(d, "amount").unwrap_or(0.0)),
                g(st, "period_start"), g(st, "period_end"),
            ));
        }
        if let Some(u) = gf(st, "unitemized_deductions").filter(|u| *u != 0.0) {
            rows.push(base(
                "deduction", &json!("unitemized"), &json!("Total deductions (not itemised)"), -html::round2(u),
                g(st, "period_start"), g(st, "period_end"),
            ));
        }
    }
    rows.sort_by(|a, b| {
        let ka = (gs(a, "date").unwrap_or("").to_string(), g(a, "payment_id").as_i64().unwrap_or(0));
        let kb = (gs(b, "date").unwrap_or("").to_string(), g(b, "payment_id").as_i64().unwrap_or(0));
        ka.cmp(&kb)
    });
    rows
}

/// `json.dumps(v, indent=2)`: ASCII-only output like Python's default `ensure_ascii`.
pub fn py_json_dumps(v: &Value) -> String {
    let s = serde_json::to_string_pretty(v).unwrap_or_default();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{:04x}", u));
            }
        }
    }
    out
}

pub fn render_export(rows: &[Value], fmt: &str) -> Result<String> {
    if fmt == "json" {
        return Ok(py_json_dumps(&Value::Array(rows.to_vec())));
    }
    let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::CRLF).from_writer(Vec::new());
    let csv_err = |e: csv::Error| WbError::new("Error", e.to_string());
    w.write_record(EXPORT_COLUMNS).map_err(csv_err)?;
    for r in rows {
        w.write_record(EXPORT_COLUMNS.iter().map(|k| crate::ctx::cell(g(r, k)))).map_err(csv_err)?;
    }
    let bytes = w.into_inner().map_err(|e| WbError::new("Error", e.to_string()))?;
    String::from_utf8(bytes).map_err(|e| WbError::new("Error", e.to_string()))
}

pub fn export_year(wbk: &mut Wrapbook, year: i64, fmt: &str, with_detail: bool) -> Result<(String, Vec<Value>)> {
    let rows = export_rows(&year_stubs(wbk, year, with_detail, None)?);
    Ok((render_export(&rows, fmt)?, rows))
}

// ── PDFs ─────────────────────────────────────────────────────────────────

pub fn stub_filename(p: &Value) -> String {
    let issued = gs(p, "issued_iso").filter(|s| !s.is_empty()).unwrap_or("undated");
    format!("{issued}-{}-{}.pdf", slug(gs(p, "entity"), 40), crate::ctx::pystr(g(p, "id")))
}

pub fn download_pdf(wbk: &mut Wrapbook, payment_id: i64, out_path: &str) -> Result<Value> {
    let data = wbk.get_bytes(&format!("/u/worker/worker_payments/{payment_id}/paystub.pdf"))?;
    if !data.starts_with(b"%PDF-") {
        return Err(eerr(format!("Wrapbook did not return a PDF for payment {payment_id}")));
    }
    let abs = abspath(out_path);
    if let Some(dir) = std::path::Path::new(&abs).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out_path, &data)?;
    Ok(json!({"payment_id": payment_id, "path": abs, "bytes": data.len()}))
}

pub fn download_year_pdfs(wbk: &mut Wrapbook, year: i64, out_dir: &str, overwrite: bool) -> Result<Value> {
    std::fs::create_dir_all(out_dir)?;
    let mut res = Vec::new();
    for p in payments_for_year(&all_payments(wbk, 500)?, year) {
        let path = std::path::Path::new(out_dir).join(stub_filename(&p));
        let path_s = path.to_string_lossy().into_owned();
        let id = g(&p, "id").as_i64().unwrap_or(0);
        if path.exists() && !overwrite {
            let size = std::fs::metadata(&path)?.len();
            res.push(json!({"payment_id": g(&p, "id"), "path": abspath(&path_s), "bytes": size, "skipped": true}));
            continue;
        }
        let mut d = download_pdf(wbk, id, &path_s)?;
        d["skipped"] = json!(false);
        res.push(d);
    }
    Ok(Value::Array(res))
}
