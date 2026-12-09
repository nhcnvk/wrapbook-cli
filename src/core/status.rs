//! Submission status, payments, paystubs and week exports.
//! Port of wrapbook_cli/core/status.py.

#![allow(clippy::collapsible_if)]

use crate::backend::Wrapbook;
use crate::bail;
use crate::core::documents::abspath;
use crate::core::parse;
use crate::ctx::pystr;
use crate::error::Result;
use crate::html::money;
use serde_json::{Map, Value, json};

pub const EXPORT_COLUMNS: [&str; 13] = ["week_ending", "day", "start", "meal_1", "meal_2", "end", "time_worked",
    "time_recognized", "location", "standard_wages", "overtime_wages", "meal_penalties", "day_gross"];

pub fn payments(wb: &mut Wrapbook, project_id: Option<i64>, max_pages: usize) -> Result<Value> {
    let project_id = project_id.filter(|p| *p != 0);
    let mut path = match project_id {
        Some(p) => format!("/u/projects/{p}/payments"),
        None => "/u/worker/payments".to_string(),
    };
    let mut out: Vec<Value> = vec![];
    let mut seen: Vec<Value> = vec![];
    for _ in 0..max_pages {
        let html = wb.get_html(&path, project_id.map(|_| "project_worker_payments_index"))?;
        let parsed = parse::parse_payments(&html);
        let rows: Vec<Value> = parsed.as_array().cloned().unwrap_or_default().into_iter().filter(|r| !seen.contains(&r["id"])).collect();
        if rows.is_empty() {
            break;
        }
        seen.extend(rows.iter().map(|r| r["id"].clone()));
        out.extend(rows);
        match parse::next_page_link(&html) {
            Some(n) => path = n,
            None => break,
        }
    }
    Ok(json!(out))
}

pub fn download_paystub(wb: &mut Wrapbook, payment_id: i64, out_path: &str) -> Result<Value> {
    let data = wb.get_bytes(&format!("/u/worker/worker_payments/{payment_id}/paystub.pdf"))?;
    if !data.starts_with(b"%PDF-") {
        bail!("RuntimeError", "Wrapbook did not return a PDF for this paystub");
    }
    let abs = abspath(out_path);
    if let Some(dir) = std::path::Path::new(&abs).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(out_path, &data)?;
    Ok(json!({"payment_id": payment_id, "path": abs, "bytes": data.len()}))
}

fn join_meal(v: &Value) -> Value {
    match v.as_array() {
        Some(a) if !a.is_empty() => {
            let parts: Vec<String> = a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect();
            json!(parts.join("-"))
        }
        _ => Value::Null,
    }
}

pub fn week_rows(tc: &Value) -> Vec<Value> {
    let mut rows = vec![];
    let empty = vec![];
    for d in tc["days"].as_array().unwrap_or(&empty) {
        let t = &d["times"];
        let it = &d["items"];
        let m = |k: &str| money(it[k].as_str());
        let f = |x: Option<f64>| x.map(|v| json!(v)).unwrap_or(Value::Null);
        rows.push(json!({
            "week_ending": tc.get("week_ending").cloned().unwrap_or(Value::Null),
            "day": d["day"],
            "start": t["Start"],
            "meal_1": join_meal(&t["Meal 1"]),
            "meal_2": join_meal(&t["Meal 2"]),
            "end": t["End"],
            "time_worked": it["Time Worked"],
            "time_recognized": it["Time Recognized"],
            "location": it["Work Location"],
            "standard_wages": f(m("Standard Wages")),
            "overtime_wages": f(m("Overtime Wages")),
            "meal_penalties": f(m("Meal Penalties")),
            "day_gross": d["gross"],
        }));
    }
    rows
}

/// Python `json.dumps(..., indent=2)` (ensure_ascii on).
fn dumps_ascii(v: &Value) -> String {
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

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\r', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

fn cell(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(x) => pystr(x),
    }
}

/// fmt: "csv" | "json"
pub fn export_week(tc: &Value, fmt: &str) -> Result<String> {
    let rows = week_rows(tc);
    if fmt == "json" {
        let mut timecard = Map::new();
        if let Some(m) = tc.as_object() {
            for (k, v) in m {
                if k != "days" {
                    timecard.insert(k.clone(), v.clone());
                }
            }
        }
        return Ok(dumps_ascii(&json!({"timecard": timecard, "days": rows})));
    }
    let mut buf = String::new();
    let mut line = |cols: Vec<String>| {
        buf.push_str(&cols.iter().map(|c| csv_field(c)).collect::<Vec<_>>().join(","));
        buf.push_str("\r\n");
    };
    line(EXPORT_COLUMNS.iter().map(|c| c.to_string()).collect());
    for r in &rows {
        line(EXPORT_COLUMNS.iter().map(|c| cell(r.get(*c))).collect());
    }
    for a in tc["allowances"].as_array().cloned().unwrap_or_default() {
        let mut r = Map::new();
        r.insert("week_ending".into(), tc.get("week_ending").cloned().unwrap_or(Value::Null));
        r.insert("day".into(), json!(format!("{} {}", pystr(&a["type"]), pystr(&a["date"]))));
        r.insert("day_gross".into(), a["total"].clone());
        line(EXPORT_COLUMNS.iter().map(|c| cell(r.get(*c))).collect());
    }
    Ok(buf)
}
