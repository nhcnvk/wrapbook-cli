//! Write paths that fill Wrapbook's own forms in a tab (`Wrapbook::tab`): timecard save,
//! kit/box fee, submit discovery, new timecard. Port of the methods on `Wrapbook` in
//! wrapbook_cli/utils/wrapbook_backend.py. Dry run unless `apply`. TODO(port, agent A).

use crate::backend::Wrapbook;
use crate::error::Result;
use serde_json::Value;

/// days: [{"date": "YYYY-MM-DD", "fields": {localized_*: "h:mmAM" | ""}}]
pub fn fill_timecard(_wb: &mut Wrapbook, _project_id: i64, _submission_id: i64, _days: &Value, _apply: bool) -> Result<Value> { todo!() }
#[allow(clippy::too_many_arguments)]
pub fn add_kit_rental(_wb: &mut Wrapbook, _project_id: i64, _submission_id: i64, _week_start: &str, _date: &str,
                      _units: f64, _unit_amount: f64, _notes: &str, _files: &[String], _apply: bool) -> Result<Value> { todo!() }
pub fn discover_submit(_wb: &mut Wrapbook, _project_id: i64, _submission_id: i64, _confirm: bool) -> Result<Value> { todo!() }
pub fn create_timecard(_wb: &mut Wrapbook, _project_id: i64, _start_date: &str, _apply: bool) -> Result<Value> { todo!() }
