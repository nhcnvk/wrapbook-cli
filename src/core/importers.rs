//! Import a work week from Crew Call's job report CSV.
//! Port of wrapbook_cli/core/importers.py. TODO(port, agent A).

use crate::error::Result;
use serde_json::Value;

/// -> {"job": {...}, "totals": {...}, "days": [...]}  (errors use kind "ValueError")
pub fn parse_crewcall_report(_text: &str) -> Result<Value> { todo!() }
/// -> (Wrapbook day entries, notes for the user)
pub fn crewcall_to_days(_report: &Value) -> Result<(Vec<Value>, Vec<String>)> { todo!() }
