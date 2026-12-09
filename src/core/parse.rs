//! Parsers for Wrapbook's server-rendered worker pages (pure functions, no I/O).
//! Port of wrapbook_cli/core/parse.py. TODO(port, agent A): replace the `todo!()` bodies.

use serde_json::Value;

pub const TIME_FIELDS: [&str; 6] = [
    "localized_start_at", "localized_end_at",
    "localized_meal_1_start_at", "localized_meal_1_end_at",
    "localized_meal_2_start_at", "localized_meal_2_end_at",
];

/// `/u/projects` -> {"current": [...], "past": [...]}
pub fn parse_projects(_html: &str) -> Value { todo!("parse_projects") }
/// `/u/projects/<id>/details` -> {"submissions": [...], "nav": {...}, "title": ...}
pub fn parse_project_details(_html: &str) -> Value { todo!("parse_project_details") }
/// Timecard read view.
pub fn parse_timecard(_html: &str) -> Value { todo!("parse_timecard") }
/// Draft timecard edit form.
pub fn parse_timecard_form(_html: &str) -> Value { todo!("parse_timecard_form") }
/// "New timecard" modal -> [{"start_date", "week_ending"}]
pub fn parse_new_timecard_options(_html: &str) -> Value { todo!("parse_new_timecard_options") }
/// Kit rental view modal.
pub fn parse_kit_rental(_html: &str) -> Value { todo!("parse_kit_rental") }
/// Payments tables -> [ {...} ]
pub fn parse_payments(_html: &str) -> Value { todo!("parse_payments") }
pub fn next_page_link(_html: &str) -> Option<String> { todo!("next_page_link") }
pub fn parse_withholding_forms(_html: &str) -> Value { todo!("parse_withholding_forms") }
pub fn parse_year_end_forms(_html: &str) -> Value { todo!("parse_year_end_forms") }
pub fn parse_project_documents(_html: &str) -> Value { todo!("parse_project_documents") }
/// Project id (as a string key, like JSON) -> onboarding tooltip or null.
pub fn parse_onboarding_flags(_html: &str) -> Value { todo!("parse_onboarding_flags") }
/// `/u/worker` -> {"items": {...}, "ssn_on_file": bool}
pub fn parse_worker_profile(_html: &str) -> Value { todo!("parse_worker_profile") }
