//! Projects, workweeks and timecards: reads against the live Wrapbook app.
//! Port of wrapbook_cli/core/projects.py.

#![allow(clippy::collapsible_if)]

use crate::backend::Wrapbook;
use crate::core::parse;
use crate::error::Result;
use serde_json::{Value, json};

fn put(v: &mut Value, k: &str, x: Value) {
    if let Some(m) = v.as_object_mut() {
        m.insert(k.to_string(), x);
    }
}

pub fn list_projects(wb: &mut Wrapbook, include_past: bool) -> Result<Value> {
    let mut data = parse::parse_projects(&wb.get_html("/u/projects", None)?);
    if !include_past {
        if let Some(m) = data.as_object_mut() {
            m.shift_remove("past");
        }
    }
    Ok(data)
}

pub fn project_details(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/details"), None)?;
    let mut d = parse::parse_project_details(&html);
    put(&mut d, "project_id", json!(project_id));
    Ok(d)
}

/// Workweeks Wrapbook will let you start a new timecard for.
pub fn open_weeks(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    Ok(parse::parse_new_timecard_options(
        &wb.get_html(&format!("/u/projects/{project_id}/submissions/new"), Some("modal_frame"))?,
    ))
}

pub fn timecard(wb: &mut Wrapbook, project_id: i64, submission_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/submissions/{submission_id}"), None)?;
    let mut tc = parse::parse_timecard(&html);
    put(&mut tc, "project_id", json!(project_id));
    put(&mut tc, "submission_id", json!(submission_id));
    Ok(tc)
}

pub fn timecard_form(wb: &mut Wrapbook, project_id: i64, submission_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/submissions/{submission_id}/edit"), None)?;
    Ok(parse::parse_timecard_form(&html))
}

pub fn kit_rental(wb: &mut Wrapbook, project_id: i64, kit_id: i64) -> Result<Value> {
    let html = wb.get_html(&format!("/u/projects/{project_id}/kit-rentals/{kit_id}"), Some("modal_frame"))?;
    let mut d = parse::parse_kit_rental(&html);
    put(&mut d, "project_id", json!(project_id));
    put(&mut d, "kit_id", json!(kit_id));
    Ok(d)
}
