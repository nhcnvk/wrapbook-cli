//! Write paths that fill Wrapbook's own forms in a tab (`Wrapbook::tab`): timecard save,
//! kit/box fee, submit discovery, new timecard. Port of the methods on `Wrapbook` in
//! wrapbook_cli/utils/wrapbook_backend.py. Dry run unless `apply`.

#![allow(clippy::collapsible_if)]

use crate::backend::{Tab, Wrapbook, num};
use crate::bail;
use crate::core::timecard::py_repr;
use crate::error::Result;
use serde_json::{Value, json};
use std::time::Duration;

const JS_FILL_TIMECARD: &str = r#"
(days) => {
  const form = document.querySelector('form[id^="form_payables_submission_"]');
  if (!form) return {error: 'Timecard edit form not found (timecard is not a draft, or the page changed)'};
  const dateInputs = [...form.querySelectorAll('input[name$="[date]"][name^="payables_submission[shifts_attributes]"]')];
  const byDate = Object.fromEntries(dateInputs.map(i => [i.value, i.name.match(/\[(\d+)\]\[date\]/)[1]]));
  const touched = [];
  const dayOnly = [];
  for (const d of days) {
    const idx = byDate[d.date];
    if (idx === undefined) return {error: `Date ${d.date} is not on this timecard (week has ${Object.keys(byDate).join(', ')})`};
    touched.push(idx);
    // Wrapbook keeps a day's time inputs disabled (so they're never submitted) until its
    // "worked day" checkbox is ticked. Click it so Wrapbook's own handler enables them.
    const working = Object.values(d.fields).some(v => v);
    const inRow = sel => [...form.querySelectorAll(sel)].find(e =>
      e.closest('[data-timecard--user-workday-index]')?.getAttribute('data-timecard--user-workday-index') === String(idx));
    const expand = inRow('[data-action*="user-workday#expandDay"]');
    if (working && expand && expand.offsetParent !== null) expand.click();
    const wd = form.querySelector(`input[type=checkbox][name="payables_submission[shifts_attributes][${idx}][detail_attributes][worked_day]"]`);
    if (wd && wd.checked !== working) wd.click();
    const start = form.querySelector(`[name="payables_submission[shifts_attributes][${idx}][detail_attributes][localized_start_at]"]`);
    if (working && wd && start && start.disabled) {
      // Day-rate deals record worked days only: Wrapbook keeps the time inputs off for them.
      dayOnly.push(d.date);
      continue;
    }
    for (const [field, value] of Object.entries(d.fields)) {
      const el = form.querySelector(`[name="payables_submission[shifts_attributes][${idx}][detail_attributes][${field}]"]`);
      if (!el) return {error: `Field ${field} not found for ${d.date}`};
      if (working && el.disabled) return {error: `Wrapbook kept ${field} disabled on ${d.date} after marking the day worked; check the day in Wrapbook`};
      const fp = el._flatpickr || el.closest('.flatpickr')?._flatpickr;
      if (value === '' || value === null) { if (fp) fp.clear(); else el.value = ''; }
      else if (fp) fp.setDate(value, true, 'h:iK'); else el.value = value;
      el.dispatchEvent(new Event('input', {bubbles: true}));
      el.dispatchEvent(new Event('change', {bubbles: true}));
      if ((el.value || '') !== (value || '')) return {error: `Wrapbook rejected ${field}=${value} on ${d.date} (field shows '${el.value}')`};
    }
  }
  const fd = [...new FormData(form).entries()]
    .filter(([k]) => k !== 'authenticity_token')
    .filter(([k]) => !k.includes('shifts_attributes') || touched.some(i => k.includes(`[shifts_attributes][${i}]`)));
  return {form_action: form.getAttribute('action'), method: 'PATCH', form_data: fd,
          dates: days.map(d => d.date), worked_day_only: dayOnly,
          warnings: dayOnly.map(d => `${d}: this deal records worked days only, so the day is marked worked and the times are not sent`)};
}
"#;

const JS_SET_RATES: &str = r#"
(days) => {
  const form = document.querySelector('form[id^="form_payables_submission_"]');
  if (!form) return {error: 'Timecard edit form not found (timecard is not a draft, or the page changed)'};
  const dateInputs = [...form.querySelectorAll('input[name$="[date]"][name^="payables_submission[shifts_attributes]"]')];
  const byDate = Object.fromEntries(dateInputs.map(i => [i.value, i.name.match(/\[(\d+)\]\[date\]/)[1]]));
  const rates = [];
  let changed = 0;
  for (const d of days) {
    if (!d.rate) continue;
    const idx = byDate[d.date];
    if (idx === undefined) return {error: `Date ${d.date} is not on this timecard (week has ${Object.keys(byDate).join(', ')})`};
    const el = form.querySelector(`[name="payables_submission[shifts_attributes][${idx}][rate_id]"]`);
    if (!el) return {error: `No rate field on ${d.date}; this deal has no rate choice`};
    const options = el.tagName === 'SELECT'
      ? [...el.options].filter(o => o.value).map(o => [o.value, (o.text || '').trim()])
      : [[el.value, el.value]];
    const list = options.map(o => `${o[0]} = ${o[1]}`).join('; ');
    const m = String(d.rate).trim(), lm = m.toLowerCase();
    let hits = options.filter(o => o[0] === m);
    if (!hits.length) hits = options.filter(o => lm && o[1].toLowerCase().includes(lm));
    if (hits.length === 0) return {error: `No rate matches '${d.rate}' on ${d.date}. Rates: ${list}`};
    if (hits.length > 1) return {error: `Rate '${d.rate}' is ambiguous on ${d.date}. Rates: ${list}`};
    const [id, label] = hits[0];
    if (el.value !== id) {
      el.value = id;
      el.dispatchEvent(new Event('change', {bubbles: true}));
      changed++;
    }
    rates.push({date: d.date, rate_id: id, label});
  }
  return {rates, changed};
}
"#;

const JS_DISCOVER_SUBMIT: &str = r#"
() => {
  const cssPath = el => {
    if (el.id) return '#' + CSS.escape(el.id);
    const parts = [];
    while (el && el.nodeType === 1 && parts.length < 6) {
      let p = el.tagName.toLowerCase();
      const sib = el.parentElement ? [...el.parentElement.children].filter(c => c.tagName === el.tagName) : [];
      if (sib.length > 1) p += `:nth-of-type(${sib.indexOf(el) + 1})`;
      parts.unshift(p); el = el.parentElement;
      if (el && el.id) { parts.unshift('#' + CSS.escape(el.id)); break; }
    }
    return parts.join(' > ');
  };
  const main = document.querySelector('main') || document.body;
  const submit_buttons = [...main.querySelectorAll('button, input[type=submit], a')]
    .filter(b => /\bsubmit\b/i.test(b.innerText || b.value || '') && !/log ?out/i.test(b.innerText || ''))
    .map(b => ({text: (b.innerText || b.value || '').trim(), selector: cssPath(b),
                form_action: b.form ? b.form.getAttribute('action') : (b.getAttribute('href') || null)}));
  const boxes = [...main.querySelectorAll('input[type=checkbox]')]
    .filter(c => /attest|certif|accurate|true and correct|agree/i.test((c.closest('label')?.innerText || '') + ' ' + c.name));
  return {submit_buttons, attestation_selectors: boxes.map(cssPath),
          attestation_text: boxes.map(c => (c.closest('label')?.innerText || '').trim())};
}
"#;

/// Same-origin date picker update from the kit/box fee form (verbatim from the Python backend).
const JS_SET_DATE: &str = r#"([sel, v]) => { const el = document.querySelector(sel);
                     const fp = el._flatpickr || el.closest('.flatpickr')?._flatpickr;
                     if (fp) fp.setDate(v, true, 'Y-m-d'); else el.value = v;
                     el.dispatchEvent(new Event('change', {bubbles: true})); }"#;

/// `locator.click()` on the first (or last) match.
const JS_CLICK: &str = "([s, last]) => { const all = document.querySelectorAll(s);
               const el = last ? all[all.length - 1] : all[0];
               el.scrollIntoView({block: 'center'}); el.click(); }";

const JS_FLASH: &str = "() => [...document.querySelectorAll('#flash-alerts, .flash, [role=alert]')].map(e => e.innerText.trim()).filter(Boolean)";

fn put(v: &mut Value, k: &str, x: Value) {
    if let Some(m) = v.as_object_mut() {
        m.insert(k.to_string(), x);
    }
}

/// Visible validation messages after a rejected save.
const JS_FORM_ERRORS: &str = "() => [...new Set([...document.querySelectorAll(\
    '.form-input__error, .form-input--error .form-input__hint, [role=alert], .flash--error, .inline-banner--error .inline-banner__title')]\
    .map(e => e.innerText.trim()).filter(Boolean))].slice(0, 10)";

/// The error for a save whose request went out but whose answer never came. Never retried.
pub const SAVE_NO_ANSWER: &str = "Save was clicked but Wrapbook did not answer in time. Check Wrapbook \
                                  before trying again, or it may be saved twice.";

/// Turn a save's HTTP status into Ok (2xx/3xx) or an error. 4xx carries Wrapbook's own validation
/// messages read from the page (Turbo re-renders the form on a 422).
pub fn check_save_status(tab: &mut Tab<'_>, status: u16, what: &str) -> Result<()> {
    if status < 400 {
        return Ok(());
    }
    let errs = tab.eval(JS_FORM_ERRORS, Value::Null)?;
    let errs: Vec<String> = errs.as_array().map(|a| a.iter().filter_map(|e| e.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if errs.is_empty() {
        bail!("WrapbookError", "Wrapbook rejected {what} (HTTP {status}); nothing was saved");
    }
    bail!("WrapbookError", "Wrapbook rejected {what} (HTTP {status}): {}", errs.join("; "));
}

/// Click `selector` (first or last match) and wait for the save request to `action` to be answered
/// (not for a navigation: Turbo updates the page in place). Never retried once clicked.
fn click_and_save(tab: &mut Tab<'_>, selector: &str, last: bool, action: &str, what: &str, timeout: Duration) -> Result<u16> {
    if tab.count(selector)? == 0 {
        bail!("WrapbookError", "Element not found on the page: {selector}");
    }
    let status = match tab.act_and_wait_save(JS_CLICK, json!([selector, last]), action, timeout) {
        Ok(s) => s,
        Err(e) if e.message.contains("TimeoutError") => bail!("WrapbookError", "{SAVE_NO_ANSWER}"),
        Err(e) => return Err(e),
    };
    check_save_status(tab, status, what)?;
    Ok(status)
}

/// Click `selector` (first or last match) and wait for the resulting navigation.
fn click_and_navigate(tab: &mut Tab<'_>, selector: &str, last: bool, timeout: Duration) -> Result<()> {
    if tab.count(selector)? == 0 {
        bail!("WrapbookError", "Element not found on the page: {selector}");
    }
    tab.act_and_wait_navigation(JS_CLICK, json!([selector, last]), timeout)?;
    Ok(())
}

/// Fill days on a draft timecard form. Dry run unless apply (then clicks Save).
///
/// days: [{"date": "YYYY-MM-DD", "fields": {localized_*: "h:mmAM" | ""}, "rate": optional id or label substring}]
pub fn fill_timecard(wb: &mut Wrapbook, project_id: i64, submission_id: i64, days: &Value, apply: bool) -> Result<Value> {
    let mut tab = wb.tab(&format!("/u/projects/{project_id}/submissions/{submission_id}/edit"))?;
    let mut rates = Value::Null;
    if days.as_array().is_some_and(|a| a.iter().any(|d| d["rate"].as_str().is_some_and(|r| !r.is_empty()))) {
        let r = tab.eval(JS_SET_RATES, days.clone())?;
        if let Some(e) = r.get("error").filter(|e| !e.is_null() && e.as_str() != Some("")) {
            bail!("WrapbookError", "{}", e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string()));
        }
        if r["changed"].as_i64().unwrap_or(0) > 0 {
            // Wrapbook fetches the rate-dependent fields (Turbo stream) after the change.
            tab.wait_network_idle(Duration::from_secs(15))?;
        }
        rates = r["rates"].clone();
    }
    let mut result = tab.eval(JS_FILL_TIMECARD, days.clone())?;
    if let Some(e) = result.get("error").filter(|e| !e.is_null() && e.as_str() != Some("")) {
        bail!("WrapbookError", "{}", e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string()));
    }
    if !rates.is_null() {
        put(&mut result, "rates", rates);
    }
    put(&mut result, "applied", json!(false));
    if apply {
        let action = result["form_action"].as_str().unwrap_or("").to_string();
        let status = click_and_save(&mut tab, r#"[data-tracking-id="timecard.worker-save"]"#, false, &action, "the timecard", Duration::from_secs(60))?;
        put(&mut result, "applied", json!(true));
        put(&mut result, "response_status", json!(status));
        let url = tab.url()?;
        put(&mut result, "after_url", json!(url));
        let flash = tab.eval(JS_FLASH, Value::Null)?;
        put(&mut result, "flash", flash);
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
pub fn add_kit_rental(wb: &mut Wrapbook, project_id: i64, submission_id: i64, week_start: &str, date: &str,
                      units: f64, unit_amount: f64, notes: &str, files: &[String], apply: bool) -> Result<Value> {
    let qs = format!("date={date}&end_date={date}&payables_submission_id={submission_id}&start_date={week_start}");
    let mut tab = wb.tab(&format!("/u/projects/{project_id}/kit-rentals/new?{qs}"))?;
    let form = format!(r#"form[action="/u/projects/{project_id}/kit-rentals"]"#);
    if tab.count(&form)? == 0 {
        bail!("WrapbookError", "Kit/box fee form not found. Is the kit/box fee enabled on this project?");
    }
    tab.fill(&format!(r#"{form} [name="payable_kit_rental[units]"]"#), &num(units))?;
    tab.fill(&format!(r#"{form} [name="payable_kit_rental[unit_amount]"]"#), &num(unit_amount))?;
    tab.fill(&format!(r#"{form} [name="payable_kit_rental[notes]"]"#), notes)?;
    let date_sel = format!(r#"{form} [name="payable_kit_rental[date]"]"#);
    if tab.count(&date_sel)? == 0 {
        bail!("WrapbookError", "Element not found on the page: {date_sel}");
    }
    tab.eval(JS_SET_DATE, json!([r#"[name="payable_kit_rental[date]"]"#, date]))?;
    if !files.is_empty() {
        tab.set_input_files(&format!(r#"{form} input[type=file][name="payable_kit_rental[append_files][]"]"#), files)?;
    }
    let fd = tab.form_data(&form)?;
    let date_value = tab.input_value(&date_sel)?;
    let mut result = json!({"form_data": fd, "date_value": date_value, "applied": false});
    if apply {
        let action = format!("/u/projects/{project_id}/kit-rentals");
        let status = click_and_save(&mut tab, &format!(r#"{form} button[type=submit][name="payables_submission_id"]"#), false, &action, "the kit/box fee", Duration::from_secs(120))?;
        put(&mut result, "applied", json!(true));
        put(&mut result, "response_status", json!(status));
        let url = tab.url()?;
        put(&mut result, "after_url", json!(url));
    }
    Ok(result)
}

/// Find the submit/attestation controls on a timecard. Clicks them only with `confirm`.
pub fn discover_submit(wb: &mut Wrapbook, project_id: i64, submission_id: i64, confirm: bool) -> Result<Value> {
    let mut tab = wb.tab(&format!("/u/projects/{project_id}/submissions/{submission_id}"))?;
    let mut found = tab.eval(JS_DISCOVER_SUBMIT, Value::Null)?;
    put(&mut found, "submitted", json!(false));
    if confirm {
        let buttons = found["submit_buttons"].as_array().cloned().unwrap_or_default();
        if buttons.is_empty() {
            bail!("WrapbookError", "No Submit control found on this timecard (is it still a draft with entries?)");
        }
        for sel in found["attestation_selectors"].as_array().cloned().unwrap_or_default() {
            tab.check(sel.as_str().unwrap_or(""))?;
        }
        click_and_navigate(&mut tab, buttons[0]["selector"].as_str().unwrap_or(""), false, Duration::from_secs(60))?;
        put(&mut found, "submitted", json!(true));
        let url = tab.url()?;
        put(&mut found, "after_url", json!(url));
    }
    Ok(found)
}

fn options_repr(options: &Value) -> String {
    let items: Vec<String> = options
        .as_array()
        .map(|a| {
            a.iter()
                .map(|o| {
                    let parts: Vec<String> =
                        o.as_array().map(|p| p.iter().map(|x| py_repr(x.as_str().unwrap_or(""))).collect()).unwrap_or_default();
                    format!("[{}]", parts.join(", "))
                })
                .collect()
        })
        .unwrap_or_default();
    format!("[{}]", items.join(", "))
}

pub fn create_timecard(wb: &mut Wrapbook, project_id: i64, start_date: &str, apply: bool) -> Result<Value> {
    let mut tab = wb.tab(&format!("/u/projects/{project_id}/submissions/new"))?;
    let sel = r#"form[action$="/submissions"] select[name="start_date"]"#;
    if tab.count(sel)? == 0 {
        bail!("WrapbookError", "No 'new timecard' form on this project");
    }
    let options = tab.eval("sel => [...document.querySelector(sel).options].map(o => [o.value, o.text])", json!(sel))?;
    let open = options.as_array().is_some_and(|a| a.iter().any(|o| o[0].as_str() == Some(start_date)));
    if !open {
        bail!("WrapbookError", "Week starting {start_date} is not open. Open weeks: {}", options_repr(&options));
    }
    tab.select_option(sel, start_date)?;
    let mut result = json!({"start_date": start_date, "options": options, "applied": false});
    if apply {
        let action = format!("/u/projects/{project_id}/submissions");
        let status = click_and_save(&mut tab, r#"form[action$="/submissions"] button[type=submit]"#, true, &action, "the new timecard", Duration::from_secs(60))?;
        put(&mut result, "applied", json!(true));
        put(&mut result, "response_status", json!(status));
        let url = tab.url()?;
        put(&mut result, "after_url", json!(url));
    }
    Ok(result)
}
