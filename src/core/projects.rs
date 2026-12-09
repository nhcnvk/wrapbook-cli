//! Projects, workweeks and timecards: reads against the live Wrapbook app.
//! Port of wrapbook_cli/core/projects.py. TODO(port, agent A).

use crate::backend::Wrapbook;
use crate::error::Result;
use serde_json::Value;

pub fn list_projects(_wb: &mut Wrapbook, _include_past: bool) -> Result<Value> { todo!() }
pub fn project_details(_wb: &mut Wrapbook, _project_id: i64) -> Result<Value> { todo!() }
pub fn open_weeks(_wb: &mut Wrapbook, _project_id: i64) -> Result<Value> { todo!() }
pub fn timecard(_wb: &mut Wrapbook, _project_id: i64, _submission_id: i64) -> Result<Value> { todo!() }
pub fn timecard_form(_wb: &mut Wrapbook, _project_id: i64, _submission_id: i64) -> Result<Value> { todo!() }
pub fn kit_rental(_wb: &mut Wrapbook, _project_id: i64, _kit_id: i64) -> Result<Value> { todo!() }
