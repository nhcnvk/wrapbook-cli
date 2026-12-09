//! Tax documents (withholding forms, year-end W-2/1099s) and onboarding status. Read-only.
//! Port of wrapbook_cli/core/documents.py. TODO(port, agent A).

use crate::backend::Wrapbook;
use crate::error::Result;
use serde_json::Value;

pub fn tax_documents(_wb: &mut Wrapbook) -> Result<Value> { todo!() }
/// Python `_safe(name)`.
pub fn safe_name(_name: &str) -> String { todo!() }
/// Python `_write_pdf(data, path)` -> {"path", "bytes"}; errors if not a PDF.
pub fn write_pdf(_data: &[u8], _path: &str) -> Result<Value> { todo!() }
/// kind: "all" | "year-end" | "withholding"
pub fn download_tax_documents(_wb: &mut Wrapbook, _out_dir: &str, _year: Option<i64>, _kind: &str, _ids: &[i64]) -> Result<Value> { todo!() }
pub fn project_documents(_wb: &mut Wrapbook, _project_id: i64) -> Result<Value> { todo!() }
pub fn download_project_documents(_wb: &mut Wrapbook, _project_id: i64, _out_dir: &str) -> Result<Value> { todo!() }
pub fn onboarding_status(_wb: &mut Wrapbook, _project_id: Option<i64>) -> Result<Value> { todo!() }
