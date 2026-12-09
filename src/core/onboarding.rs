//! Worker onboarding wizard (/u/worker-onboarding/w/<id>/...): Personal details -> Startwork -> Payments -> Review.
//! Port of wrapbook_cli/core/onboarding_flow.py.
//!
//! Only "confirm personal details as they are" is automated. E-signing startwork documents and the final
//! attestation are left to the worker in Wrapbook.

use crate::backend::{Wrapbook, rel};
use crate::core::account::pyrepr;
use crate::core::documents::{safe_name, write_pdf};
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

/// Fetch `review` (Wrapbook redirects it to the first unfinished step) and return the final URL + HTML.
/// GET only.
fn fetch_current(wb: &mut Wrapbook, wid: i64) -> Result<(String, String)> {
    let r = wb.anchor_eval(
        "u => fetch(u, {headers: {Accept: 'text/html'}}).then(async r => ({u: r.url, t: await r.text()}))",
        json!(format!("{}review", base(wid))),
    )?;
    Ok((rel(r["u"].as_str().unwrap_or("")), r["t"].as_str().unwrap_or("").to_string()))
}

/// Where the wizard is: Wrapbook redirects any later step back to the first unfinished one.
pub fn current(wb: &mut Wrapbook, wid: i64) -> Result<Value> {
    let (at, html) = fetch_current(wb, wid)?;
    let mut doc = h::parse(&html);
    h::decompose(&mut doc, "script, style, svg");
    let main = h::doc_select_one(&doc, "main")
        .or_else(|| h::doc_select_one(&doc, "body"))
        .unwrap_or(h::root(&doc));
    let text: String = h::lines(main).join("\n").chars().take(3000).collect();
    Ok(json!({"wizard_id": wid, "at": at, "steps": steps(&html), "text": text, "items": parse_items(&html)}))
}

fn item_kind(href: &str) -> &'static str {
    let path = href.split('?').next().unwrap_or("");
    if let Some(code) = path.strip_prefix("/u/worker/forms/") {
        let code = code.trim_end_matches('/');
        if code.starts_with("W4") {
            "federal_withholding"
        } else if h::re(r"^[A-Za-z]{2}\d+").is_match(code) {
            "state_withholding"
        } else {
            "other"
        }
    } else if path.starts_with("/u/worker/W-9-form") {
        "w9"
    } else if h::re(r"^/u/projects/\d+/I-9/").is_match(path) {
        "i9"
    } else if h::re(r"^/u/projects/\d+/startwork-requirements/\d+/acknowledgements").is_match(path) {
        "sign_document"
    } else {
        "other"
    }
}

/// The Startwork page's item links: `[{title, subtitle, kind, optional, status, href, requirement_id}]`.
///
/// Each item is a `documents-card` anchor with a title and subtitle line. Wrapbook marks a finished item with
/// a `check` icon in the card; unfinished ones carry a `signature` (or other) icon. `status` is "done" for a
/// check icon or "Completed"/"Signed" text, "pending" for any other icon, and null when there is no marker.
pub fn parse_items(html: &str) -> Vec<Value> {
    let doc = h::parse(html);
    let root = h::root(&doc);
    let pat = h::re(r"^/u/(worker/forms/|worker/W-9-form|projects/\d+/(I-9/|startwork-requirements/\d+/acknowledgements))");
    let done_text = h::re(r"(?i)\b(completed|signed)\b");
    let optional_text = h::re(r"(?i)\boptional\b");
    let mut seen: Vec<String> = vec![];
    let mut out: Vec<Value> = vec![];
    for a in h::find_all_attr_re(root, "a", "href", &pat) {
        let Some(title_el) = h::select_one(a, ".documents-card__text") else { continue };
        let href = h::attr_or(a, "href");
        let key = href.split('?').next().unwrap_or(href).to_string();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let title = h::txt(title_el);
        let subtitle = h::txt_opt(h::select_one(a, ".documents-card__sub-text"));
        let kind = item_kind(href);
        let icons: Vec<&str> = h::select(a, "svg").into_iter().filter_map(|s| h::attr(s, "data-name")).collect();
        let status = if icons.contains(&"check") || done_text.is_match(&format!("{title} {subtitle}")) {
            json!("done")
        } else if !icons.is_empty() {
            json!("pending")
        } else {
            Value::Null
        };
        let optional = kind == "w9" || optional_text.is_match(&format!("{title} {subtitle}"));
        let rid = h::re(r"/startwork-requirements/(\d+)/").captures(href).and_then(|c| c[1].parse::<i64>().ok());
        out.push(json!({
            "title": title, "subtitle": subtitle, "kind": kind, "optional": optional,
            "status": status, "href": href, "requirement_id": rid,
        }));
    }
    out
}

/// The document PDF path embedded in an acknowledgement page (`data-file` on the webviewer controller div).
pub fn extract_data_file(html: &str) -> Option<String> {
    let doc = h::parse(html);
    let root = h::root(&doc);
    h::find_by(root, |e| h::has_attr(e, "data-file") && !h::attr_or(e, "data-file").is_empty())
        .map(|e| h::attr_or(e, "data-file").to_string())
}

/// Download the PDFs of the current step's documents to sign. GET requests only: it never submits, signs or
/// ticks anything (opening a document page may mark it viewed in Wrapbook).
pub fn download_docs(wb: &mut Wrapbook, wid: i64, out_dir: &str) -> Result<Value> {
    let (_, html) = fetch_current(wb, wid)?;
    let mut saved: Vec<Value> = vec![];
    let mut used: Vec<String> = vec![];
    for it in parse_items(&html).into_iter().filter(|i| i["kind"] == "sign_document") {
        let title = it["title"].as_str().unwrap_or("").to_string();
        let page = wb.get_html(it["href"].as_str().unwrap_or(""), None)?;
        let Some(file) = extract_data_file(&page) else {
            return Err(err!("WrapbookError", "No document found on the page for \"{title}\""));
        };
        let data = wb.get_bytes(&file)?;
        let rid = it["requirement_id"].as_i64().unwrap_or(0);
        let mut name = safe_name(&title);
        if name.is_empty() {
            name = format!("document-{rid}");
        }
        if used.contains(&name) {
            name = format!("{name}-{rid}");
        }
        used.push(name.clone());
        let path = std::path::Path::new(out_dir).join(format!("{name}.pdf"));
        let res = write_pdf(&data, &path.to_string_lossy())?;
        saved.push(json!({"title": title, "path": res["path"], "bytes": res["bytes"]}));
    }
    Ok(json!(saved))
}

/// Follow `/u/projects/<pid>/onboard` and report where Wrapbook lands: (wizard id, step, wizard URL). GET only.
pub fn resolve_wizard(wb: &mut Wrapbook, pid: i64) -> Result<Option<(i64, String, String)>> {
    let r = wb.anchor_eval(
        "u => fetch(u, {headers: {Accept: 'text/html'}}).then(r => ({u: r.url}))",
        json!(format!("/u/projects/{pid}/onboard")),
    )?;
    Ok(wizard_from_url(r["u"].as_str().unwrap_or("")))
}

/// `https://app.wrapbook.com/u/worker-onboarding/w/<id>/<step>[/edit][?q]` -> (id, step, URL without query).
pub fn wizard_from_url(url: &str) -> Option<(i64, String, String)> {
    let c = h::re(r"/u/worker-onboarding/w/(\d+)/?([a-z-]*)").captures(url)?;
    let id: i64 = c[1].parse().ok()?;
    let step = c[2].to_string();
    let path = format!("/u/worker-onboarding/w/{id}/{step}");
    Some((id, step, format!("{}{}", crate::backend::BASE, path)))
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
        // Wait for the form's own response (Turbo may re-render in place, e.g. on a validation error);
        // field errors are read from the page below.
        let action = format!("{}personal-details", base(wid));
        let status = tab.act_and_wait_save(JS_CLICK_LAST_SUBMIT, json!(form), &action, Duration::from_secs(60))?;
        result.insert("response_status".into(), json!(status));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn card(href: &str, title: &str, sub: &str, icon: &str) -> String {
        format!(
            r#"<div class="documents-card"><a class="documents-card__action" href="{href}"><div class="documents-card__content"><p class="documents-card__text">{title}</p><p class="documents-card__sub-text">{sub}</p></div><div class="documents-card__image"><svg data-name="{icon}"><path d=""></path></svg></div></a></div>"#
        )
    }

    #[test]
    fn parses_items() {
        let html = format!(
            "<main>{}{}{}{}{}<a href=\"/u/projects/9/I-9/section-1/new\" class=\"button\">Start</a></main>",
            card("/u/worker/forms/W4101?from=flow&amp;x=1", "Federal form", "Withhold federal", "check"),
            card("/u/worker/forms/CA101?from=flow", "State form", "Withhold state", "signature"),
            card("/u/worker/W-9-form/edit?r=1", "W-9", "Only for big kit fees", "check"),
            card("/u/projects/9/I-9/section-1/new?r=1", "I-9", "Required", "signature"),
            card("/u/projects/9/startwork-requirements/77/acknowledgements/new?r=1", "Sample Memo", "Please review", "signature"),
        );
        let items = parse_items(&html);
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["federal_withholding", "state_withholding", "w9", "i9", "sign_document"]);
        assert_eq!(items[0]["status"], json!("done"));
        assert_eq!(items[0]["href"], json!("/u/worker/forms/W4101?from=flow&x=1"));
        assert_eq!(items[1]["status"], json!("pending"));
        assert_eq!(items[2]["optional"], json!(true));
        assert_eq!(items[3]["optional"], json!(false));
        assert_eq!(items[4]["requirement_id"], json!(77));
        assert_eq!(items[4]["title"], json!("Sample Memo"));
        assert_eq!(items[4]["subtitle"], json!("Please review"));
    }

    #[test]
    fn item_without_marker_is_null_and_text_marks_done() {
        let html = r#"<a href="/u/projects/1/startwork-requirements/5/acknowledgements/new"><p class="documents-card__text">Doc</p><p class="documents-card__sub-text">Signed on a date</p></a>
            <a href="/u/projects/1/startwork-requirements/6/acknowledgements/new"><p class="documents-card__text">Doc2</p><p class="documents-card__sub-text">Review</p></a>"#;
        let items = parse_items(html);
        assert_eq!(items[0]["status"], json!("done"));
        assert!(items[1]["status"].is_null());
    }

    #[test]
    fn extracts_data_file() {
        let html = r#"<div data-controller="webviewer--startwork--worker-acknowledge" data-file="/rails/active_storage/blobs/redirect/abc/Sample.pdf"></div>"#;
        assert_eq!(extract_data_file(html).as_deref(), Some("/rails/active_storage/blobs/redirect/abc/Sample.pdf"));
        assert_eq!(extract_data_file("<div></div>"), None);
    }

    #[test]
    fn wizard_url_parsing() {
        let (id, step, url) = wizard_from_url("https://app.wrapbook.com/u/worker-onboarding/w/123/startwork?x=1").unwrap();
        assert_eq!((id, step.as_str()), (123, "startwork"));
        assert_eq!(url, "https://app.wrapbook.com/u/worker-onboarding/w/123/startwork");
        assert!(wizard_from_url("https://app.wrapbook.com/u/projects").is_none());
    }

    #[test]
    fn onboard_link_cards_are_projects() {
        let html = r#"<div class="card-next"><div class="card-next__header"><h2>Co</h2><h3>Show</h3></div><div class="card-next__footer"><a href="/u/projects/42/onboard">Complete onboarding</a></div></div>"#;
        assert_eq!(crate::core::parse::parse_onboard_links(html), vec![42]);
        assert_eq!(crate::core::parse::parse_projects(html)["current"][0]["name"], json!("Show"));
    }
}
