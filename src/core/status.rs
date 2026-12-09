//! Submission status, payments, paystubs and week exports.
//! Port of wrapbook_cli/core/status.py. TODO(port, agent A).

use crate::backend::Wrapbook;
use crate::error::Result;
use serde_json::Value;

pub const EXPORT_COLUMNS: [&str; 13] = ["week_ending", "day", "start", "meal_1", "meal_2", "end", "time_worked",
    "time_recognized", "location", "standard_wages", "overtime_wages", "meal_penalties", "day_gross"];

pub fn payments(_wb: &mut Wrapbook, _project_id: Option<i64>, _max_pages: usize) -> Result<Value> { todo!() }
pub fn download_paystub(_wb: &mut Wrapbook, _payment_id: i64, _out_path: &str) -> Result<Value> { todo!() }
pub fn week_rows(_tc: &Value) -> Vec<Value> { todo!() }
/// fmt: "csv" | "json"
pub fn export_week(_tc: &Value, _fmt: &str) -> Result<String> { todo!() }
