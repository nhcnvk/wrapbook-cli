//! Import a work week from Crew Call's job report CSV ("<Job> Report - <initials>.csv").
//! Port of wrapbook_cli/core/importers.py.
//!
//! The report has one block per work day:
//!
//! ```text
//! SHOOT DAY 01,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,...,WRAP,PM TRAVEL
//! 10/14/26,,0.0,8:00 AM,1:18 PM,2:18 PM,1.0,7:30 PM,7:30 PM,0.0,7:30 PM,0.0
//! ```
//!
//! followed by pay loading lines, optional CHARGEABLE MILEAGE (with a TOTAL: row),
//! and a driving estimate. Crew Call's own pay maths is ignored: Wrapbook computes
//! pay from the times.

#![allow(clippy::collapsible_if)]

use crate::core::timecard::{build_day, py_repr};
use crate::ctx::{comma2, pyfloat};
use crate::error::Result;
use crate::{bail, err};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;

macro_rules! re {
    ($p:expr) => {{
        static R: LazyLock<Regex> = LazyLock::new(|| Regex::new($p).unwrap());
        &*R
    }};
}

/// Python `csv.reader` (excel dialect): blank lines give empty rows, quotes may span lines.
pub fn read_csv(text: &str) -> Vec<Vec<String>> {
    #[derive(PartialEq)]
    enum St {
        Start,
        Field,
        InField,
        Quoted,
        QuoteInQuoted,
    }
    let mut rows: Vec<Vec<String>> = vec![];
    let mut row: Vec<String> = vec![];
    let mut field = String::new();
    let mut st = St::Start;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let eol = c == '\n' || c == '\r';
        if eol && c == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        match st {
            St::Start if eol => rows.push(vec![]),
            St::Start | St::Field | St::InField if eol => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                st = St::Start;
            }
            St::Start | St::Field => match c {
                ',' => {
                    row.push(std::mem::take(&mut field));
                    st = St::Field;
                }
                '"' => st = St::Quoted,
                _ => {
                    field.push(c);
                    st = St::InField;
                }
            },
            St::InField => match c {
                ',' => {
                    row.push(std::mem::take(&mut field));
                    st = St::Field;
                }
                _ => field.push(c),
            },
            St::Quoted => match c {
                '"' => st = St::QuoteInQuoted,
                _ => field.push(c),
            },
            St::QuoteInQuoted => match c {
                '"' => {
                    field.push('"');
                    st = St::Quoted;
                }
                ',' => {
                    row.push(std::mem::take(&mut field));
                    st = St::Field;
                }
                _ if eol => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    st = St::Start;
                }
                _ => {
                    field.push(c);
                    st = St::InField;
                }
            },
        }
    }
    if st != St::Start {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Python `float(s)` for the strings this module sees.
fn pyfloat_parse(s: &str) -> Result<f64> {
    s.trim().parse::<f64>().map_err(|_| err!("ValueError", "could not convert string to float: {}", py_repr(s)))
}

/// Python `float(x or 0)`.
fn float_or_zero(s: Option<&str>) -> Result<f64> {
    match s {
        Some(v) if !v.is_empty() => pyfloat_parse(v),
        _ => Ok(0.0),
    }
}

fn iso(d: &str) -> Result<String> {
    use chrono::NaiveDate;
    let d = d.trim();
    let fmt = |y: i32, m: u32, dd: u32| NaiveDate::from_ymd_opt(y, m, dd).map(|x| x.format("%Y-%m-%d").to_string());
    if let Some(m) = re!(r"^(\d{1,2})/(\d{1,2})/(\d{2})$").captures(d) {
        let yy: i32 = m[3].parse().unwrap();
        let y = if yy >= 69 { 1900 + yy } else { 2000 + yy };
        if let Some(s) = fmt(y, m[1].parse().unwrap(), m[2].parse().unwrap()) {
            return Ok(s);
        }
    }
    if let Some(m) = re!(r"^(\d{1,2})/(\d{1,2})/(\d{4})$").captures(d) {
        if let Some(s) = fmt(m[3].parse().unwrap(), m[1].parse().unwrap(), m[2].parse().unwrap()) {
            return Ok(s);
        }
    }
    if let Some(m) = re!(r"^(\d{4})-(\d{1,2})-(\d{1,2})$").captures(d) {
        if let Some(s) = fmt(m[1].parse().unwrap(), m[2].parse().unwrap(), m[3].parse().unwrap()) {
            return Ok(s);
        }
    }
    bail!("ValueError", "unrecognised Crew Call date {}", py_repr(d))
}

/// Python `str.title()`.
fn title(s: &str) -> String {
    let mut out = String::new();
    let mut prev_alpha = false;
    for c in s.chars() {
        if c.is_alphabetic() {
            if prev_alpha {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            prev_alpha = true;
        } else {
            out.push(c);
            prev_alpha = false;
        }
    }
    out
}

fn is_digits_after_dot_removed(v: &str) -> bool {
    let t = v.replacen('.', "", 1);
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
}

/// -> {"job": {...}, "totals": {...}, "days": [...]}  (errors use kind "ValueError")
pub fn parse_crewcall_report(text: &str) -> Result<Value> {
    let rows = read_csv(text);
    let mut job = Map::new();
    if rows.len() > 1 && rows[0].first().map(String::as_str) == Some("JOB NAME") {
        job.insert("name".into(), json!(rows[1].first().cloned().unwrap_or_default()));
        job.insert("company".into(), rows[1].get(1).map(|c| json!(c)).unwrap_or(Value::Null));
    }
    let mut totals = Map::new();
    for (i, r) in rows.iter().enumerate() {
        if r.len() >= 2 && r[0] == "LABOR" && r[1] == "EQUIPMENT" && i + 1 < rows.len() {
            totals = Map::new();
            for (hd, v) in r.iter().zip(rows[i + 1].iter()) {
                if is_digits_after_dot_removed(v) {
                    totals.insert(hd.to_lowercase(), json!(pyfloat_parse(v)?));
                }
            }
        }
    }
    let mut days: Vec<Map<String, Value>> = vec![];
    let mut current: Option<usize> = None;
    for (i, r) in rows.iter().enumerate() {
        let is_day = !r.is_empty() && re!(r"^[A-Z][A-Z ]*DAY \d+$").is_match(r[0].trim()) && r.iter().any(|x| x == "CALL");
        if is_day {
            let vals: &[String] = rows.get(i + 1).map(Vec::as_slice).unwrap_or(&[]);
            let mut col: Vec<(String, String)> = vec![];
            for (j, hd) in r.iter().enumerate() {
                let v = vals.get(j).map(|x| x.trim().to_string()).unwrap_or_default();
                let k = hd.trim().to_string();
                match col.iter_mut().find(|(ck, _)| *ck == k) {
                    Some(slot) => slot.1 = v,
                    None => col.push((k, v)),
                }
            }
            let get = |k: &str| col.iter().find(|(ck, _)| ck == k).map(|(_, v)| v.as_str());
            let mut meals: Vec<String> = vec![];
            for n in ["1ST", "2ND"] {
                let ms = get(&format!("{n} MEAL START"));
                let me = get(&format!("{n} MEAL END"));
                let ml = get(&format!("{n} MEAL LENGTH"));
                let length = float_or_zero(ml).unwrap_or(0.0);
                if let (Some(ms), Some(me)) = (ms, me) {
                    if !ms.is_empty() && !me.is_empty() && length > 0.0 && ms != me {
                        meals.push(format!("{ms}-{me}"));
                    }
                }
            }
            let first = vals.first().ok_or_else(|| err!("IndexError", "list index out of range"))?;
            let mut d = Map::new();
            d.insert("label".into(), json!(title(r[0].trim())));
            d.insert("date".into(), json!(iso(first)?));
            d.insert("start".into(), get("CALL").map(|x| json!(x)).unwrap_or(Value::Null));
            d.insert("end".into(), get("WRAP").map(|x| json!(x)).unwrap_or(Value::Null));
            d.insert("meals".into(), json!(meals));
            d.insert("am_travel_h".into(), json!(float_or_zero(get("AM TRAVEL"))?));
            d.insert("pm_travel_h".into(), json!(float_or_zero(get("PM TRAVEL"))?));
            d.insert("mileage_miles".into(), Value::Null);
            days.push(d);
            current = Some(days.len() - 1);
        } else if let (Some(cur), true) = (current, r.first().map(String::as_str) == Some("CHARGEABLE MILEAGE")) {
            let mut j = i + 1;
            while j < rows.len() && !rows[j].is_empty() && rows[j][0] != "TOTAL:" {
                j += 1;
            }
            if j < rows.len() && !rows[j].is_empty() {
                if let Some(m) = rows[j].get(2).and_then(|v| pyfloat_parse(v).ok()) {
                    days[cur].insert("mileage_miles".into(), json!(m));
                }
            }
        }
    }
    Ok(json!({"job": job, "totals": totals, "days": days}))
}

/// Turn parsed report days into validated Wrapbook day entries (+ notes for the user).
pub fn crewcall_to_days(report: &Value) -> Result<(Vec<Value>, Vec<String>)> {
    let mut out: Vec<Value> = vec![];
    let mut notes: Vec<String> = vec![];
    let f = |d: &Value, k: &str| d[k].as_f64().unwrap_or(0.0);
    for d in report["days"].as_array().cloned().unwrap_or_default() {
        let meals: Vec<String> = d["meals"].as_array().map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let mut entry = build_day(d["date"].as_str().unwrap_or(""), d["start"].as_str(), d["end"].as_str(), &meals, false)?;
        entry["source"] = d["label"].clone();
        out.push(entry);
        let (am, pm) = (f(&d, "am_travel_h"), f(&d, "pm_travel_h"));
        let date = d["date"].as_str().unwrap_or("");
        let label = d["label"].as_str().unwrap_or("");
        if am != 0.0 || pm != 0.0 {
            notes.push(format!(
                "{date} {label}: Crew Call logged travel ({}h AM / {}h PM). It was not entered; \
                 Wrapbook's Left Hotel/Arr. Hotel fields are not on this project's form.",
                pyfloat(am),
                pyfloat(pm)
            ));
        }
        let miles = f(&d, "mileage_miles");
        if miles != 0.0 {
            notes.push(format!(
                "{date} {label}: {} chargeable miles. This CLI doesn't \
                 enter mileage yet; add it in Wrapbook (Mileage allowance) if the production pays it.",
                pyfloat(miles)
            ));
        }
    }
    if let Some(eq) = report["totals"]["equipment"].as_f64().filter(|e| *e != 0.0) {
        notes.push(format!("Crew Call shows ${} equipment. Add it with `kit add`.", comma2(eq)));
    }
    Ok((out, notes))
}

// ── Crew Call Xero invoice export ────────────────────────────────────────

/// Crew Call's Xero invoice CSV -> {"invoice": {...}, "days": [...], "kit": [...], "mileage": [...], "notes": [...]}.
///
/// One row per invoice line; descriptions span several lines. Day lines (`... (Normal 1.0x)`) carry
/// the call/wrap span and the lunch deduction; overtime lines (`... (Overtime 1.5x)`) extend the wrap.
/// The export has no dates for days and no meal start/end, so this is preview material only. Pay
/// amounts of day lines are deliberately left out.
pub fn parse_crewcall_xero(text: &str) -> Result<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n").replace('\r', "\n");
    let rows = read_csv(&text);
    let Some(header) = rows.iter().find(|r| r.iter().any(|c| c.trim_start_matches('*') == "InvoiceNumber")) else {
        bail!("ValueError", "Not a Crew Call Xero invoice export (no InvoiceNumber column)");
    };
    let col = |name: &str| header.iter().position(|c| c.trim().trim_start_matches('*') == name);
    let (Some(c_item), Some(c_desc)) = (col("InventoryItemCode"), col("Description")) else {
        bail!("ValueError", "Xero export needs InventoryItemCode and Description columns");
    };
    let (c_qty, c_amt) = (col("Quantity"), col("UnitAmount"));
    let (c_num, c_ref, c_date) = (col("InvoiceNumber"), col("Reference"), col("InvoiceDate"));
    let hi = rows.iter().position(|r| std::ptr::eq(r, header)).unwrap_or(0);
    let cell = |r: &Vec<String>, c: Option<usize>| c.and_then(|i| r.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
    let time_re = re!(r"(?i)(\d{1,2}:\d{2}\s*[AP]M)\s*-\s*(\d{1,2}:\d{2}\s*[AP]M)(?:\s*\(\s*-\s*(\d+)\s*m\s*Lunch\s*\))?");
    let norm = |s: &str| re!(r"\s+").replace_all(s.trim(), " ").to_string();

    let mut invoice = Map::new();
    let mut days: Vec<Map<String, Value>> = vec![];
    let mut kit: Vec<Value> = vec![];
    let mut mileage: Vec<Value> = vec![];
    let mut notes: Vec<String> = vec![];
    let mut overtime: Vec<(String, String, String, String)> = vec![]; // label, mult, start, end
    for r in rows.iter().skip(hi + 1) {
        let item = cell(r, Some(c_item));
        let desc = r.get(c_desc).cloned().unwrap_or_default();
        if item.is_empty() && desc.trim().is_empty() {
            continue;
        }
        if invoice.is_empty() {
            invoice.insert("number".into(), json!(cell(r, c_num)));
            invoice.insert("reference".into(), json!(cell(r, c_ref)));
            invoice.insert("date".into(), json!(cell(r, c_date)));
        }
        let lines: Vec<String> = desc.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let qty = cell(r, c_qty).parse::<f64>().ok();
        let amt = cell(r, c_amt).parse::<f64>().ok();
        let first = lines.first().cloned().unwrap_or_default();
        let dates: Vec<String> = if first.starts_with("Dates:") {
            re!(r"\d{1,2}/\d{1,2}/\d{2,4}").find_iter(&first).filter_map(|m| iso(m.as_str()).ok()).collect()
        } else {
            vec![]
        };
        if item.to_lowercase().starts_with("mileage") {
            let rate = re!(r"\$(\d+(?:\.\d+)?)\s*/\s*mi").captures(&item).and_then(|m| m[1].parse::<f64>().ok());
            for l in lines.iter().skip(if first.starts_with("Dates:") { 1 } else { 0 }) {
                let Some((label, rest)) = l.split_once(':') else { continue };
                let legs: Vec<f64> = re!(r"(\d+(?:\.\d+)?)\s*mi").captures_iter(rest.split('=').next().unwrap_or(""))
                    .filter_map(|m| m[1].parse().ok()).collect();
                let total = rest.split('=').nth(1).and_then(|t| re!(r"(\d+(?:\.\d+)?)").captures(t)).and_then(|m| m[1].parse::<f64>().ok())
                    .or_else(|| if legs.is_empty() { None } else { Some(legs.iter().sum()) });
                mileage.push(json!({"label": norm(label), "dates": dates, "legs_miles": legs, "miles": total, "rate_per_mile": rate}));
            }
            if lines.len() <= usize::from(first.starts_with("Dates:")) {
                mileage.push(json!({"label": null, "dates": dates, "legs_miles": [], "miles": qty, "rate_per_mile": rate}));
            }
        } else if first.starts_with("Dates:") {
            kit.push(json!({"item": item, "dates": dates, "units": qty, "unit_amount": amt}));
        } else if item.contains("(Overtime") {
            let mult = re!(r"(\d+(?:\.\d+)?)\s*x").captures(&item).map(|m| m[1].to_string()).unwrap_or_default();
            match lines.get(1).and_then(|l| time_re.captures(l)) {
                Some(t) => overtime.push((norm(&first).to_lowercase(), mult, norm(&t[1]), norm(&t[2]))),
                None => notes.push(format!("Overtime line for {} has no time span; skipped.", norm(&first))),
            }
        } else if item.contains("(Normal") {
            let Some(t) = lines.get(1).and_then(|l| time_re.captures(l)) else {
                notes.push(format!("{} has no time span; skipped.", norm(&first)));
                continue;
            };
            let role = item.split('(').next().unwrap_or("").trim().to_string();
            let mut d = Map::new();
            d.insert("label".into(), json!(norm(&first)));
            d.insert("role".into(), json!(role));
            d.insert("date".into(), Value::Null);
            d.insert("call".into(), json!(norm(&t[1])));
            d.insert("wrap".into(), json!(norm(&t[2])));
            d.insert("normal_wrap".into(), json!(norm(&t[2])));
            d.insert("lunch_minutes".into(), t.get(3).and_then(|m| m.as_str().parse::<i64>().ok()).map(|m| json!(m)).unwrap_or(Value::Null));
            d.insert("minimum_day".into(), json!(lines.iter().skip(2).find(|l| l.starts_with('*')).map(|l| l.trim_matches('*').trim().to_string())));
            d.insert("overtime".into(), json!([]));
            days.push(d);
        } else {
            notes.push(format!("Unrecognised line item '{item}'; ignored."));
        }
    }
    for (label, mult, start, end) in overtime {
        match days.iter_mut().find(|d| d["label"].as_str().map(|l| l.to_lowercase()) == Some(label.clone())) {
            Some(d) => {
                d["overtime"].as_array_mut().unwrap().push(json!({"multiplier": mult, "start": start, "end": end}));
                d.insert("wrap".into(), json!(end));
            }
            None => notes.push(format!("Overtime line '{label}' matches no day line; ignored.")),
        }
    }
    Ok(json!({"invoice": invoice, "days": days, "kit": kit, "mileage": mileage, "notes": notes}))
}
