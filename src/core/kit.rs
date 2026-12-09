//! Kit/box fee entries (Wrapbook's `payable_kit_rental` form).
//! Port of wrapbook_cli/core/allowances.py (errors use kind "KitError"). TODO(port, agent A).

use crate::error::Result;
use serde_json::Value;

pub fn build_kit(_date: &str, _daily: f64, _units: f64, _items: Option<&str>, _items_file: Option<&str>, _files: &[String]) -> Result<Value> { todo!() }
/// [(name, daily_rate, qty)] -> item list text.
pub fn kit_list_from_lines(_lines: &[(String, f64, f64)], _days: f64) -> String { todo!() }
