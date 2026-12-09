//! Tax documents (withholding forms, year-end W-2/1099s) and onboarding status. Read-only.
//! Port of wrapbook_cli/core/documents.py.

#![allow(clippy::collapsible_if)]

use crate::backend::Wrapbook;
use crate::core::parse;
use crate::error::Result;
use crate::html::re;
use crate::bail;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

/// Python `os.path.abspath`: absolute and normalised (no `..`/`.`), symlinks untouched.
pub fn abspath(p: &str) -> String {
    let path = Path::new(p);
    let joined: PathBuf = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

pub fn tax_documents(wb: &mut Wrapbook) -> Result<Value> {
    let withholding = parse::parse_withholding_forms(&wb.get_html("/u/worker/tax-documents?tab=tax_withholdings", None)?);
    let year_end = parse::parse_year_end_forms(&wb.get_html("/u/worker/tax-documents?tab=tax_forms", None)?);
    Ok(json!({"withholding": withholding, "year_end": year_end}))
}

/// Python `_safe(name)`.
pub fn safe_name(name: &str) -> String {
    static R: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^A-Za-z0-9._-]+").unwrap());
    R.replace_all(name, "-").trim_matches('-').to_string()
}

/// Python `_write_pdf(data, path)` -> {"path", "bytes"}; errors if not a PDF.
pub fn write_pdf(data: &[u8], path: &str) -> Result<Value> {
    if !data.starts_with(b"%PDF-") {
        let base = Path::new(path).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        bail!("RuntimeError", "Wrapbook did not return a PDF for {base}");
    }
    let abs = abspath(path);
    if let Some(dir) = Path::new(&abs).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, data)?;
    Ok(json!({"path": abs, "bytes": data.len()}))
}

/// Merge a JSON object's entries into `base` (Python `{..., **res}`).
fn merged(mut base: Map<String, Value>, res: Value) -> Value {
    if let Value::Object(m) = res {
        for (k, v) in m {
            base.insert(k, v);
        }
    }
    Value::Object(base)
}

fn s_of(v: &Value) -> String {
    crate::ctx::pystr(v)
}

/// Save year-end forms and/or withholding forms as PDFs into out_dir.
///
/// kind: "year-end", "withholding" or "all". `year` filters year-end forms. `ids` picks specific year-end forms.
pub fn download_tax_documents(wb: &mut Wrapbook, out_dir: &str, year: Option<i64>, kind: &str, ids: &[i64]) -> Result<Value> {
    let docs = tax_documents(wb)?;
    let mut saved: Vec<Value> = vec![];
    let join = |name: &str| Path::new(out_dir).join(name).to_string_lossy().into_owned();
    if kind == "all" || kind == "year-end" {
        for d in docs["year_end"].as_array().cloned().unwrap_or_default() {
            if let Some(y) = year.filter(|y| *y != 0) {
                if d["year"].as_i64() != Some(y) {
                    continue;
                }
            }
            if !ids.is_empty() && !d["id"].as_i64().is_some_and(|i| ids.contains(&i)) {
                continue;
            }
            let name = format!("{}-{}-{}.pdf", s_of(&d["year"]), safe_name(d["form"].as_str().unwrap_or("")), s_of(&d["id"]));
            let data = wb.get_bytes(d["href"].as_str().unwrap_or(""))?;
            let res = write_pdf(&data, &join(&name))?;
            let mut base = Map::new();
            base.insert("type".into(), json!("year-end"));
            base.insert("year".into(), d["year"].clone());
            base.insert("form".into(), d["form"].clone());
            base.insert("id".into(), d["id"].clone());
            saved.push(merged(base, res));
        }
    }
    if kind == "withholding" || (kind == "all" && ids.is_empty() && year.is_none_or(|y| y == 0)) {
        for d in docs["withholding"].as_array().cloned().unwrap_or_default() {
            let name = format!("withholding-{}.pdf", safe_name(d["form"].as_str().unwrap_or("")));
            let data = wb.get_bytes(d["download"].as_str().unwrap_or(""))?;
            let res = write_pdf(&data, &join(&name))?;
            let mut base = Map::new();
            base.insert("type".into(), json!("withholding"));
            base.insert("form".into(), d["form"].clone());
            saved.push(merged(base, res));
        }
    }
    Ok(json!(saved))
}

pub fn project_documents(wb: &mut Wrapbook, project_id: i64) -> Result<Value> {
    let mut d = parse::parse_project_documents(&wb.get_html(&format!("/u/projects/{project_id}/documents"), None)?);
    if let Some(m) = d.as_object_mut() {
        m.insert("project_id".into(), json!(project_id));
    }
    Ok(d)
}

pub fn download_project_documents(wb: &mut Wrapbook, project_id: i64, out_dir: &str) -> Result<Value> {
    let d = project_documents(wb, project_id)?;
    let mut saved: Vec<Value> = vec![];
    for doc in d["startwork"].as_array().cloned().unwrap_or_default() {
        let Some(pdf) = doc["pdf"].as_str().filter(|p| !p.is_empty()) else { continue };
        let name = format!("{project_id}-{}.pdf", safe_name(doc["document"].as_str().unwrap_or("")));
        let data = wb.get_bytes(pdf)?;
        let res = write_pdf(&data, &Path::new(out_dir).join(name).to_string_lossy())?;
        let mut base = Map::new();
        base.insert("document".into(), doc["document"].clone());
        saved.push(merged(base, res));
    }
    Ok(json!(saved))
}

/// Python `_signed(v)`.
pub fn signed(v: Option<&str>) -> bool {
    match v {
        Some(v) => !v.is_empty() && (v.starts_with("Signed") || v.starts_with("Viewed") || v.contains("No signature required")),
        None => false,
    }
}

/// Account-level items plus, per project, the card's onboarding state, I-9 and start paperwork.
pub fn onboarding_status(wb: &mut Wrapbook, project_id: Option<i64>) -> Result<Value> {
    let profile = parse::parse_worker_profile(&wb.get_html("/u/worker", None)?);
    let projects_html = wb.get_html("/u/projects", None)?;
    let flags = parse::parse_onboarding_flags(&projects_html);
    let flags = flags.as_object().cloned().unwrap_or_default();
    let mut names: Vec<(Value, Value)> = vec![];
    if let Some(cur) = parse::parse_projects(&projects_html)["current"].as_array() {
        for p in cur {
            names.push((p["id"].clone(), p["name"].clone()));
        }
    }
    let onboard_ids = parse::parse_onboard_links(&projects_html);
    let ids: Vec<i64> = match project_id.filter(|p| *p != 0) {
        Some(p) => vec![p],
        None => flags.keys().filter_map(|k| k.parse::<i64>().ok()).collect(),
    };
    let mut out_projects: Vec<Value> = vec![];
    for pid in ids {
        // Only projects whose card links /onboard have an open wizard; don't probe the others.
        let wizard = if onboard_ids.contains(&pid) { crate::core::onboarding::resolve_wizard(wb, pid)? } else { None };
        let docs = project_documents(wb, pid)?;
        let startwork = docs["startwork"].as_array().cloned().unwrap_or_default();
        let pending: Vec<Value> = startwork
            .iter()
            .filter(|s| !signed(s["your_signature"].as_str()))
            .map(|s| s["document"].clone())
            .collect();
        let i9 = if docs["i9"].is_null() { Value::Null } else { docs["i9"]["status"].clone() };
        let state = flags.get(&pid.to_string()).cloned().unwrap_or(Value::Null);
        let name = names.iter().rev().find(|(i, _)| i.as_i64() == Some(pid)).map(|(_, n)| n.clone()).unwrap_or(Value::Null);
        let complete = state.as_str().unwrap_or("").to_lowercase() == "onboarding complete" && pending.is_empty();
        let mut proj = json!({
            "project_id": pid, "project": name, "onboarding": state,
            "complete": complete,
            "i9": i9, "startwork": startwork, "pending_signatures": pending,
            "finish_url": format!("https://app.wrapbook.com/u/projects/{pid}/details"),
        });
        if let Some((wid, step, url)) = wizard {
            proj["wizard_id"] = json!(wid);
            proj["wizard_step"] = json!(step);
            proj["finish_url"] = json!(url);
            proj["wizard_url"] = json!(url);
        }
        out_projects.push(proj);
    }
    let todo = re(r"(?i)to be completed|required|missing|not (yet )?added");
    let account = profile["items"].as_object().cloned().unwrap_or_default();
    let account_todo: Vec<Value> = account
        .iter()
        .filter(|(_, v)| todo.is_match(v.as_str().unwrap_or("")))
        .map(|(k, _)| json!(k))
        .collect();
    Ok(json!({"account": account, "account_todo": account_todo, "projects": out_projects}))
}
