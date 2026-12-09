//! Worker onboarding wizard (/u/worker-onboarding/w/<id>/...): Personal details -> Startwork -> Payments -> Review.
//! Port of wrapbook_cli/core/onboarding_flow.py.
//!
//! Only "confirm personal details as they are" is automated. E-signing startwork documents and the final
//! attestation are left to the worker in Wrapbook.

use crate::backend::{Wrapbook, rel};
use crate::core::account::pyrepr;
use crate::err;
use crate::error::Result;
use crate::html::{self as h};
use serde_json::{Map, Value, json};
use std::time::Duration;

pub fn base(wid: i64) -> String {
    format!("/u/worker-onboarding/w/{wid}/")
}

pub fn steps(html: &str) -> Value {
    let doc = h::parse(html);
    let root = h::root(&doc);
    let num = h::re(r"^\d+\.");
    let mut out: Vec<(String, String)> = Vec::new();
    for a in h::find_all_attr_re(root, "a", "href", &h::re(r"^/u/worker-onboarding/w/\d+/")) {
        let label = h::txt(a);
        let href = h::attr_or(a, "href");
        if num.is_match(&label) && out.iter().all(|o| o.1 != href) {
            out.push((label, href.to_string()));
        }
    }
    Value::Array(out.into_iter().map(|(s, hr)| json!({"step": s, "href": hr})).collect())
}

/// Where the wizard is: Wrapbook redirects any later step back to the first unfinished one.
pub fn current(wb: &mut Wrapbook, wid: i64) -> Result<Value> {
    let r = wb.anchor_eval(
        "u => fetch(u, {headers: {Accept: 'text/html'}}).then(async r => ({u: r.url, t: await r.text()}))",
        json!(format!("{}review", base(wid))),
    )?;
    let html = r["t"].as_str().unwrap_or("");
    let mut doc = h::parse(html);
    h::decompose(&mut doc, "script, style, svg");
    let main = h::doc_select_one(&doc, "main")
        .or_else(|| h::doc_select_one(&doc, "body"))
        .unwrap_or(h::root(&doc));
    let text: String = h::lines(main).join("\n").chars().take(3000).collect();
    Ok(json!({"wizard_id": wid, "at": rel(r["u"].as_str().unwrap_or("")), "steps": steps(html), "text": text}))
}

const JS_STATE: &str = r##"sel => {
  const f = document.querySelector(sel);
  const missing = [...f.querySelectorAll('[required]')].filter(e => e.offsetParent !== null && !e.value).map(e => e.name);
  const wt = f.querySelector('input[name="worker[worker_type]"]:checked');
  return {worker_type: wt ? wt.value : null, missing_required: missing,
          fields: [...new FormData(f).keys()].filter(k => k !== 'authenticity_token').length};
}"##;

/// What the Next button needs: whether the form's last submit button is disabled, and every unticked
/// checkbox with its label (Wrapbook keeps Next disabled until `worker[confirm_accurate]`, a perjury
/// certification, is ticked by the worker).
pub const JS_NEXT_STATE: &str = r##"sel => {
  const f = document.querySelector(sel);
  const all = f.querySelectorAll('button[type="submit"]');
  const b = all.length ? all[all.length - 1] : null;
  const labelOf = c => {
    const l = c.closest('label') || (c.id ? document.querySelector(`label[for="${CSS.escape(c.id)}"]`) : null);
    return ((l && (l.innerText || l.textContent)) || '').replace(/\s+/g, ' ').trim();
  };
  const unticked = [...f.querySelectorAll('input[type=checkbox]')].filter(c => !c.checked && !c.disabled)
    .map(c => ({name: c.name || null, label: labelOf(c), required: c.required}));
  return {has_submit: !!b, submit_disabled: !!(b && (b.disabled || b.getAttribute('aria-disabled') === 'true')),
          unticked};
}"##;

/// Refusal when Next can't be clicked as-is. The CLI never ticks certifications for the worker.
pub fn next_blocked(next: &Value) -> Option<String> {
    if next["submit_disabled"] != json!(true) {
        return None;
    }
    let boxes: Vec<String> = next["unticked"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let label = c["label"].as_str().filter(|l| !l.is_empty());
                    let name = c["name"].as_str().unwrap_or("?");
                    match label {
                        Some(l) => format!("\"{l}\" ({name})"),
                        None => name.to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let what = if boxes.is_empty() {
        "Wrapbook keeps the Next button disabled".to_string()
    } else {
        format!("Wrapbook keeps the Next button disabled until this is ticked: {}", boxes.join("; "))
    };
    Some(format!(
        "{what}. The CLI never ticks certifications for you: open the personal details step in Wrapbook, \
         check the details, tick it yourself, and click Next there (or re-run this afterwards)."
    ))
}

/// Click the form's last submit button (Next), like `locator(form + ' button[type="submit"]').last.click()`.
const JS_CLICK_LAST_SUBMIT: &str = r##"sel => {
  const all = document.querySelectorAll(sel + ' button[type="submit"]');
  if (!all.length) throw new Error('submit button not found');
  const b = all[all.length - 1];
  b.scrollIntoView({block: 'center'}); b.click();
}"##;

/// Submit step 1 exactly as pre-filled (no field changes). Dry run returns field names + fill state only.
pub fn confirm_personal_details(wb: &mut Wrapbook, wid: i64, apply: bool) -> Result<Value> {
    let mut tab = wb.tab(&format!("{}personal-details/edit", base(wid)))?;
    let form = format!(r#"form[action="{}personal-details"]"#, base(wid));
    if tab.count(&form)? == 0 {
        return Err(err!(
            "WrapbookError",
            "Personal details form not found (step already done, or the page changed)"
        ));
    }
    let state = tab.eval(JS_STATE, json!(form))?;
    let mut result = Map::new();
    result.insert("wizard_id".into(), json!(wid));
    if let Some(m) = state.as_object() {
        for (k, v) in m {
            result.insert(k.clone(), v.clone());
        }
    }
    result.insert("applied".into(), json!(false));
    let missing = state["missing_required"].as_array().map(|a| !a.is_empty()).unwrap_or(false);
    if missing {
        return Err(err!(
            "WrapbookError",
            "Required fields are empty: {}. Fill them in Wrapbook first.",
            pyrepr(&state["missing_required"])
        ));
    }
    // Checked in dry runs too: never click (or wait on) a disabled Next.
    let next = tab.eval(JS_NEXT_STATE, json!(form))?;
    if let Some(msg) = next_blocked(&next) {
        return Err(err!("WrapbookError", "{msg}"));
    }
    if apply {
        tab.act_and_wait_navigation(JS_CLICK_LAST_SUBMIT, json!(form), Duration::from_secs(60))?;
        let url = tab.url()?;
        let errs = tab.eval_expr(
            "[...document.querySelectorAll('.form-input__error, [role=alert], .flash--error')]\
             .map(e => e.innerText.trim()).filter(Boolean)",
        )?;
        result.insert("applied".into(), json!(true));
        result.insert("after_url".into(), json!(rel(&url)));
        let errs: Vec<Value> = errs.as_array().map(|a| a.iter().take(10).cloned().collect()).unwrap_or_default();
        result.insert("errors".into(), Value::Array(errs));
    }
    Ok(Value::Object(result))
}
