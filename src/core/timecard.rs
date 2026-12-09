//! Timecard day edits: time parsing, validation, and the field map for Wrapbook's form.
//! Port of wrapbook_cli/core/timecard.py (errors use kind "TimeError").
//!
//! Wrapbook computes hours, overtime, meal penalties and gross. This module only
//! turns what the user typed into the values Wrapbook's time pickers accept
//! (flatpickr format `h:iK`, e.g. `8:00AM`), and catches obvious input errors
//! before anything reaches the browser.

#![allow(clippy::collapsible_if)]

use crate::error::{Result, WbError};
use crate::html::round2;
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

pub const FIELD_MAP: [(&str, &str); 6] = [
    ("start", "localized_start_at"),
    ("end", "localized_end_at"),
    ("meal1_start", "localized_meal_1_start_at"),
    ("meal1_end", "localized_meal_1_end_at"),
    ("meal2_start", "localized_meal_2_start_at"),
    ("meal2_end", "localized_meal_2_end_at"),
];

fn field(name: &str) -> &'static str {
    FIELD_MAP.iter().find(|(k, _)| *k == name).map(|(_, v)| *v).unwrap()
}

/// Python `repr(str)`.
pub fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// True for a `YYYY-MM-DD` string that is a real calendar date (Python `date.fromisoformat`).
pub fn is_iso_date(s: &str) -> bool {
    let Some(m) = re!(r"^(\d{4})-(\d{2})-(\d{2})$").captures(s) else { return false };
    let (y, mo, d): (i32, u32, u32) = (m[1].parse().unwrap(), m[2].parse().unwrap(), m[3].parse().unwrap());
    chrono::NaiveDate::from_ymd_opt(y, mo, d).is_some() && y >= 1
}

fn time_err(msg: String) -> WbError {
    err!("TimeError", "{msg}")
}

/// Parse a clock time to minutes after midnight.
///
/// Accepts '07:00', '7:00', '19:30', '7am', '7:30 pm', '7:30PM', '0730',
/// and decimal hours like '7.5' (= 7:30) or '19.25'.
pub fn parse_time(s: &str) -> Result<i64> {
    let t = s.trim().to_lowercase();
    if re!(r"^\d{1,2}\.\d+$").is_match(&t) {
        let (h, frac) = t.split_once('.').unwrap();
        let f: f64 = format!("0.{frac}").parse().unwrap_or(0.0);
        let h: i64 = h.parse().map_err(|_| time_err(format!("can't read time {} (try 07:00, 7am, 19:30 or 7.5)", py_repr(s))))?;
        return check(h, (f * 60.0).round_ties_even() as i64, s);
    }
    if let Some(m) = re!(r"^(\d{1,2})(?::?(\d{2}))?\s*([ap])\.?m?\.?$").captures(&t) {
        let h: i64 = m[1].parse().unwrap();
        let mi: i64 = m.get(2).map(|x| x.as_str().parse().unwrap()).unwrap_or(0);
        if !(1..=12).contains(&h) {
            bail!("TimeError", "bad 12-hour time: {}", py_repr(s));
        }
        let h = h % 12 + if &m[3] == "p" { 12 } else { 0 };
        return check(h, mi, s);
    }
    if let Some(m) = re!(r"^(\d{1,2}):(\d{2})$").captures(&t).or_else(|| re!(r"^(\d{2})(\d{2})$").captures(&t)) {
        return check(m[1].parse().unwrap(), m[2].parse().unwrap(), s);
    }
    if re!(r"^\d{1,2}$").is_match(&t) {
        return check(t.parse().unwrap(), 0, s);
    }
    bail!("TimeError", "can't read time {} (try 07:00, 7am, 19:30 or 7.5)", py_repr(s))
}

fn check(h: i64, mi: i64, raw: &str) -> Result<i64> {
    if !((0..=23).contains(&h) && (0..=59).contains(&mi)) {
        bail!("TimeError", "time out of range: {}", py_repr(raw));
    }
    Ok(h * 60 + mi)
}

/// Minutes after midnight -> flatpickr 'h:iK' ('8:00AM', '12:30PM', '12:05AM').
pub fn to_wrapbook(minutes: i64) -> String {
    let minutes = minutes.rem_euclid(24 * 60);
    let (h, mi) = (minutes / 60, minutes % 60);
    let ap = if h < 12 { "AM" } else { "PM" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{h12}:{mi:02}{ap}")
}

pub fn to_24h(minutes: i64) -> String {
    let minutes = minutes.rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// '13:00-13:30' / '1pm-1:30pm' / '1pm to 1:30pm' -> (start, end) minutes.
pub fn parse_range(s: &str) -> Result<(i64, i64)> {
    let parts: Vec<&str> = re!(r"\s*(?:-|–|to)\s*").splitn(s.trim(), 2).collect();
    if parts.len() != 2 {
        bail!("TimeError", "meal must be a range like 13:00-13:30, got {}", py_repr(s));
    }
    Ok((parse_time(parts[0])?, parse_time(parts[1])?))
}

/// Unroll an end time past midnight onto the start's timeline.
fn span(start: i64, end: i64) -> (i64, i64) {
    (start, if end > start { end } else { end + 24 * 60 })
}

/// Validate one day's entry and return {"date", "fields", "summary", "warnings"}.
///
/// `fields` uses Wrapbook form field names; values are '' to clear.
pub fn build_day(date: &str, start: Option<&str>, end: Option<&str>, meals: &[String], clear: bool) -> Result<Value> {
    if !is_iso_date(date) {
        bail!("TimeError", "date must be YYYY-MM-DD, got {}", py_repr(date));
    }
    if clear {
        let fields: Map<String, Value> = FIELD_MAP.iter().map(|(_, v)| (v.to_string(), json!(""))).collect();
        return Ok(json!({"date": date, "fields": fields, "summary": {"cleared": true}, "warnings": []}));
    }
    let (start, end) = match (start, end) {
        (Some(s), Some(e)) if !s.is_empty() && !e.is_empty() => (s, e),
        _ => bail!("TimeError", "both --start and --end are required (or use clear-day)"),
    };
    if meals.len() > 2 {
        bail!("TimeError", "Wrapbook allows at most 2 meals per day");
    }
    let (s, e) = span(parse_time(start)?, parse_time(end)?);
    let mut warnings: Vec<String> = vec![];
    if e - s >= 24 * 60 {
        bail!("TimeError", "end time must differ from start time");
    }
    if e > 24 * 60 {
        warnings.push(
            "Wrap is past midnight. Check the day in Wrapbook after saving: \
             overnight handling in Wrapbook's time-only fields is unverified."
                .into(),
        );
    }
    let mut fields = Map::new();
    fields.insert(field("start").into(), json!(to_wrapbook(s)));
    fields.insert(field("end").into(), json!(to_wrapbook(e)));
    for k in ["meal1_start", "meal1_end", "meal2_start", "meal2_end"] {
        fields.insert(field(k).into(), json!(""));
    }
    let mut meal_minutes = 0;
    let mut last_end = s;
    for (i, m) in meals.iter().enumerate() {
        let i = i + 1;
        let (ms, me) = parse_range(m)?;
        let ms = if ms >= s { ms } else { ms + 24 * 60 };
        let me = if me >= ms { me } else { me + 24 * 60 };
        if !(s <= ms && ms < me && me <= e) {
            bail!("TimeError", "meal {i} ({m}) must fall inside the work day {}-{}", to_24h(s), to_24h(e));
        }
        if ms < last_end {
            bail!("TimeError", "meal {i} ({m}) overlaps the previous meal");
        }
        last_end = me;
        meal_minutes += me - ms;
        fields.insert(field(&format!("meal{i}_start")).into(), json!(to_wrapbook(ms)));
        fields.insert(field(&format!("meal{i}_end")).into(), json!(to_wrapbook(me)));
    }
    let worked = e - s - meal_minutes;
    Ok(json!({
        "date": date,
        "fields": fields,
        "summary": {"start": to_24h(s), "end": to_24h(e), "meals": meals, "hours_on_clock": round2(worked as f64 / 60.0)},
        "warnings": warnings,
    }))
}

pub fn copy_day(day: &Value, to_date: &str) -> Result<Value> {
    let mut out = json!({
        "date": to_date,
        "fields": day["fields"].clone(),
        "summary": day.get("summary").cloned().unwrap_or_else(|| json!({})),
        "warnings": day.get("warnings").cloned().unwrap_or_else(|| json!([])),
    });
    if let Some(r) = day.get("rate").filter(|r| !r.is_null()) {
        out["rate"] = r.clone();
    }
    if !is_iso_date(to_date) {
        bail!("ValueError", "Invalid isoformat string: {}", py_repr(to_date));
    }
    Ok(out)
}

/// Stage a rate matcher on a day (top-level `rate`, mirrored in `summary`).
/// Whether it matches exactly one rate is only known against the live form, at save time.
pub fn set_rate(day: &mut Value, rate: &str) -> Result<()> {
    let rate = rate.trim();
    if rate.is_empty() {
        bail!("TimeError", "--rate must not be empty");
    }
    day["rate"] = json!(rate);
    if !day["summary"].is_object() {
        day["summary"] = json!({});
    }
    day["summary"]["rate"] = json!(rate);
    Ok(())
}

/// Resolve a rate matcher against `(id, label)` options: an exact id wins, otherwise a
/// case-insensitive substring of the label, which must match exactly one option.
/// Mirrors the matcher in `JS_SET_RATES` (src/core/writes.rs); keep the two in step.
pub fn match_rate<'a>(options: &'a [(String, String)], matcher: &str) -> Result<&'a (String, String)> {
    let m = matcher.trim();
    let list = || options.iter().map(|(i, l)| format!("{i} = {l}")).collect::<Vec<_>>().join("; ");
    if let Some(o) = options.iter().find(|(i, _)| i == m) {
        return Ok(o);
    }
    let lm = m.to_lowercase();
    let hits: Vec<&(String, String)> = options.iter().filter(|(_, l)| !lm.is_empty() && l.to_lowercase().contains(&lm)).collect();
    match hits.len() {
        1 => Ok(hits[0]),
        0 => bail!("WrapbookError", "No rate matches {}. Rates: {}", py_repr(matcher), list()),
        _ => bail!("WrapbookError", "Rate {} is ambiguous. Rates: {}", py_repr(matcher), list()),
    }
}
