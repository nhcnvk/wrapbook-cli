//! Timecard day edits: time parsing, validation, and the field map for Wrapbook's form.
//! Port of wrapbook_cli/core/timecard.py (errors use kind "TimeError"). TODO(port, agent A).

use crate::error::Result;
use serde_json::Value;

/// Clock time -> minutes after midnight.
pub fn parse_time(_s: &str) -> Result<i64> { todo!() }
/// Minutes -> flatpickr "h:iK" ("8:00AM").
pub fn to_wrapbook(_minutes: i64) -> String { todo!() }
pub fn to_24h(_minutes: i64) -> String { todo!() }
pub fn parse_range(_s: &str) -> Result<(i64, i64)> { todo!() }
/// -> {"date", "fields", "summary", "warnings"}
pub fn build_day(_date: &str, _start: Option<&str>, _end: Option<&str>, _meals: &[String], _clear: bool) -> Result<Value> { todo!() }
pub fn copy_day(_day: &Value, _to_date: &str) -> Result<Value> { todo!() }
