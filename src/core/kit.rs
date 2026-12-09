//! Kit/box fee entries (Wrapbook's `payable_kit_rental` form).
//! Port of wrapbook_cli/core/allowances.py (errors use kind "KitError").

#![allow(clippy::collapsible_if)]

use crate::bail;
use crate::core::documents::abspath;
use crate::core::timecard::{is_iso_date, py_repr};
use crate::ctx::fmt_g;
use crate::error::Result;
use crate::html::round2;
use serde_json::{Value, json};

/// Validate a kit/box fee and return the values for Wrapbook's form.
///
/// `daily` is the per-unit (per-day) amount, `units` is days. `items` is the
/// kit list text that goes in "List kit items"; `items_file` reads it from a file.
/// `files` are attachments (inventory sheet, quote PDF) uploaded with the fee.
pub fn build_kit(date: &str, daily: f64, units: f64, items: Option<&str>, items_file: Option<&str>, files: &[String]) -> Result<Value> {
    if !is_iso_date(date) {
        bail!("KitError", "date must be YYYY-MM-DD, got {}", py_repr(date));
    }
    if daily <= 0.0 {
        bail!("KitError", "--daily must be a positive amount");
    }
    if units <= 0.0 {
        bail!("KitError", "--units must be positive");
    }
    let mut items: Option<String> = items.map(str::to_string);
    if let Some(f) = items_file.filter(|f| !f.is_empty()) {
        items = Some(std::fs::read_to_string(f)?.trim().to_string());
    }
    let files: Vec<String> = files.iter().map(|p| abspath(p)).collect();
    for p in &files {
        if !std::path::Path::new(p).is_file() {
            bail!("KitError", "attachment not found: {p}");
        }
    }
    if items.as_deref().is_none_or(|i| i.trim().is_empty()) && files.is_empty() {
        bail!(
            "KitError",
            "give the kit list (--items / --items-file) or attach an inventory file (--file); \
             productions need one to approve a kit fee"
        );
    }
    Ok(json!({
        "date": date,
        "units": units,
        "unit_amount": round2(daily),
        "total": round2(daily * units),
        "notes": items.unwrap_or_default().trim(),
        "files": files,
    }))
}

/// `f"{x:,.0f}"`
fn comma0(x: f64) -> String {
    let s = format!("{:.0}", x.abs());
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}{out}", if x < 0.0 && s != "0" { "-" } else { "" })
}

/// [(name, daily_rate, qty)] -> the item list text used in past Wrapbook kit fees.
pub fn kit_list_from_lines(lines: &[(String, f64, f64)], days: f64) -> String {
    let mut out: Vec<String> = vec![];
    let mut subtotal = 0.0;
    for (name, rate, qty) in lines {
        let line_total = rate * qty;
        subtotal += line_total;
        let qty_txt = if *qty != 1.0 { format!(" × {}", fmt_g(*qty)) } else { String::new() };
        out.push(format!("• {name}: ${}/day{qty_txt} = ${}", comma0(*rate), comma0(line_total)));
    }
    out.push(format!("Gear subtotal: ${}/day", comma0(subtotal)));
    if days != 1.0 {
        out.push(format!("{} days: ${}", fmt_g(days), comma0(subtotal * days)));
    }
    out.join("\n")
}
