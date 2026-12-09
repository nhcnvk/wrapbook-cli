//! Allowances and expenses beyond kit/box fees: per diem, mileage, wardrobe,
//! car/cell phone/computer/living/meal allowances and "Other" expenses.
//! Port of wrapbook_cli/core/allowances_ext.py (errors use kind "AllowanceError").
//!
//! Every kind is the same Rails modal form (`payable_<model>[...]`) posted to
//! `/u/projects/<id>/<route>` with the submit button `payables_submission_id=<sid>`.
//! Parsers here are pure; [`fill_allowance`] drives the real form in a Chrome tab and
//! returns FormData without saving unless `apply` is set.
#![allow(clippy::collapsible_if)]

use crate::backend::{Tab, Wrapbook, num};
use crate::error::{Result, WbError, wb};
use crate::html::{self, attr, has_attr, has_class, tag, txt};
use chrono::NaiveDate;
use ego_tree::NodeId;
use regex::Regex;
use scraper::ElementRef;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

pub const ERR: &str = "AllowanceError";

pub fn aerr(msg: impl Into<String>) -> WbError {
    WbError::new(ERR, msg)
}

/// How the amount of an allowance is entered in Wrapbook's form.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    /// Units x Amount per unit.
    Units,
    /// A single Amount (units fixed at 1).
    Amount,
    /// Number of miles x the production's mileage rate (computed by Wrapbook).
    Miles,
}

pub struct Kind {
    pub key: &'static str,
    pub route: &'static str,
    pub model: &'static str,
    pub entry: Entry,
    pub label: &'static str,
    /// Extra query params of the new-form URL (also used to tell kinds on one route apart).
    pub query: &'static [(&'static str, &'static str)],
    pub file_required: Option<&'static str>,
}

/// kind -> route, form model, how the amount is entered, extra query params, attachment rule.
/// Order matters (it is the order of Python's `KINDS` dict).
pub const KINDS: &[Kind] = &[
    Kind { key: "per-diem", route: "meal-per-diems", model: "payable_meal_per_diem", entry: Entry::Units,
           label: "Per diem", query: &[("taxable", "false")], file_required: None },
    Kind { key: "per-diem-taxable", route: "meal-per-diems", model: "payable_meal_per_diem", entry: Entry::Units,
           label: "Per diem (taxable)", query: &[("taxable", "true")], file_required: None },
    Kind { key: "mileage", route: "mileages", model: "payable_mileage", entry: Entry::Miles, label: "Mileage",
           query: &[], file_required: Some("mileage log") },
    Kind { key: "wardrobe", route: "wardrobes", model: "payable_wardrobe", entry: Entry::Units,
           label: "Wardrobe allowance", query: &[("wardrobe_type", "allowance")], file_required: None },
    Kind { key: "wardrobe-cleaning", route: "wardrobes", model: "payable_wardrobe", entry: Entry::Units,
           label: "Wardrobe cleaning", query: &[("wardrobe_type", "cleaning")], file_required: None },
    Kind { key: "car", route: "car-allowances", model: "payable_car_allowance", entry: Entry::Units,
           label: "Car allowance", query: &[], file_required: None },
    Kind { key: "cell-phone", route: "cell-phone-allowances", model: "payable_cell_phone_allowance",
           entry: Entry::Units, label: "Cell phone allowance", query: &[], file_required: None },
    Kind { key: "computer", route: "computer-allowances", model: "payable_computer_allowance",
           entry: Entry::Units, label: "Computer allowance", query: &[], file_required: None },
    Kind { key: "living", route: "living-allowances", model: "payable_living_allowance", entry: Entry::Units,
           label: "Living allowance", query: &[], file_required: None },
    Kind { key: "meal", route: "meal-allowances", model: "payable_meal_allowance", entry: Entry::Units,
           label: "Meal allowance", query: &[], file_required: None },
    Kind { key: "expense", route: "expenses", model: "payable_expense", entry: Entry::Amount,
           label: "Other expense", query: &[], file_required: Some("receipt") },
    Kind { key: "kit", route: "kit-rentals", model: "payable_kit_rental", entry: Entry::Units,
           label: "Kit/box fee", query: &[], file_required: None },
];

const ALIASES: &[(&str, &str)] = &[
    ("per-diems", "per-diem"), ("meal-per-diem", "per-diem"), ("meal-per-diems", "per-diem"), ("perdiem", "per-diem"),
    ("mileages", "mileage"), ("miles", "mileage"),
    ("wardrobes", "wardrobe"), ("wardrobe-allowance", "wardrobe"),
    ("car-allowance", "car"), ("car-allowances", "car"),
    ("cell", "cell-phone"), ("phone", "cell-phone"), ("cell-phone-allowance", "cell-phone"),
    ("cell-phone-allowances", "cell-phone"),
    ("computer-allowance", "computer"), ("computer-allowances", "computer"),
    ("living-allowance", "living"), ("living-allowances", "living"),
    ("meal-allowance", "meal"), ("meal-allowances", "meal"),
    ("expenses", "expense"), ("other", "expense"), ("other-expense", "expense"),
    ("kit-rental", "kit"), ("kit-rentals", "kit"), ("box", "kit"),
];

/// `KINDS[key]`.
pub fn spec(key: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.key == key)
}

/// Comma-separated kind names (Python: `", ".join(KINDS)`).
pub fn kind_names() -> String {
    KINDS.iter().map(|k| k.key).collect::<Vec<_>>().join(", ")
}

/// Python `repr()` of a str.
pub fn pyrepr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Python `os.path.abspath` (lexical, no symlink resolution).
pub fn abspath(p: &str) -> String {
    let path = Path::new(p);
    let joined = if path.is_absolute() {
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

/// `date.fromisoformat` for YYYY-MM-DD.
pub fn parse_iso_date(s: &str) -> Option<NaiveDate> {
    static R: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").unwrap());
    let c = R.captures(s)?;
    let y: i32 = c[1].parse().ok()?;
    if y < 1 {
        return None;
    }
    NaiveDate::from_ymd_opt(y, c[2].parse().ok()?, c[3].parse().ok()?)
}

/// `date.fromisoformat` raising Python's ValueError.
pub fn iso_date(s: &str) -> Result<NaiveDate> {
    parse_iso_date(s).ok_or_else(|| WbError::new("ValueError", format!("Invalid isoformat string: {}", pyrepr(s))))
}

/// CLI name, alias or Wrapbook route -> a KINDS key.
pub fn resolve_kind(kind: &str) -> Result<&'static str> {
    let k = kind.trim().to_lowercase().replace(['_', ' '], "-");
    let k = ALIASES.iter().find(|(a, _)| *a == k).map(|(_, t)| t.to_string()).unwrap_or(k);
    match KINDS.iter().find(|s| s.key == k) {
        Some(s) => Ok(s.key),
        None => Err(aerr(format!("unknown allowance kind {}; choose from {}", pyrepr(kind), kind_names()))),
    }
}

/// Wrapbook route (+ taxable/wardrobe_type query) -> KINDS key.
pub fn kind_from_route(route: &str, query: &HashMap<String, String>) -> Result<&'static str> {
    for k in KINDS {
        if k.route != route {
            continue;
        }
        if k.query.iter().all(|(qk, v)| query.get(*qk).map(String::as_str).unwrap_or(v) == *v) {
            return Ok(k.key);
        }
    }
    resolve_kind(route)
}

pub fn new_form_path(project_id: i64, submission_id: i64, week_start: &str, kind: &str, date: &str) -> Result<String> {
    let spec = spec(resolve_kind(kind)?).unwrap();
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("date", date)
        .append_pair("end_date", date)
        .append_pair("payables_submission_id", &submission_id.to_string())
        .append_pair("start_date", week_start);
    for (k, v) in spec.query {
        q.append_pair(k, v);
    }
    Ok(format!("/u/projects/{project_id}/{}/new?{}", spec.route, q.finish()))
}

// ── parsers ──────────────────────────────────────────────────────────────

fn re(pat: &str) -> Regex {
    html::re(pat)
}

fn or_null(s: String) -> Value {
    if s.is_empty() { Value::Null } else { Value::String(s) }
}

/// `_clean_label(el)`: label text without the required marker, hidden helper text and buttons.
fn clean_label(el: Option<ElementRef<'_>>) -> String {
    match el {
        None => String::new(),
        Some(e) => html::txt_without(e, ".form-input__required, .visually-hidden, button"),
    }
}

fn json_attr(s: &str) -> Result<Value> {
    serde_json::from_str(s).map_err(|e| WbError::new("JSONDecodeError", e.to_string()))
}

/// A new/edit allowance modal -> title, action, fields (+ required flags), date bounds, attachments.
pub fn parse_allowance_form(html_text: &str) -> Result<Value> {
    static ACTION_FIND: LazyLock<Regex> = LazyLock::new(|| re(r"/u/projects/\d+/[a-z-]+(/\d+)?$"));
    static ACTION: LazyLock<Regex> = LazyLock::new(|| re(r"/u/projects/(\d+)/([a-z-]+)(?:/(\d+))?$"));
    static FIELD: LazyLock<Regex> = LazyLock::new(|| re(r"^(payable_[a-z_]+)\[(.+?)\](?:\[(.+?)\])?(\[\])?$"));

    let doc = html::parse(html_text);
    let root = doc.root_element();
    let form = html::find_by(root, |e| tag(e) == "form" && has_class(e, "modal-expense")).or_else(|| {
        html::find_by(root, |e| tag(e) == "form" && attr(e, "action").is_some_and(|a| ACTION_FIND.is_match(a)))
    });
    let Some(form) = form else { return Ok(json!({"found": false})) };
    let action = attr(form, "action");
    let m = ACTION.captures(action.unwrap_or(""));
    let method = html::find_by(form, |e| tag(e) == "input" && attr(e, "name") == Some("_method"));
    let mut fields = Vec::new();
    let mut model: Option<String> = None;
    for el in html::find_all(form, &["input", "select", "textarea"]) {
        let name = match attr(el, "name") {
            Some(n) if !n.is_empty() => n,
            _ => continue,
        };
        if name == "authenticity_token" || name == "_method" || attr(el, "type") == Some("file") {
            continue;
        }
        let Some(mm) = FIELD.captures(name) else { continue };
        if model.is_none() {
            model = Some(mm[1].to_string());
        }
        if name.ends_with("[append_files][]") {
            continue;
        }
        let key = if &mm[2] == "detail_attributes" { mm.get(3).map(|g| g.as_str()) } else { Some(&mm[2]) };
        let label_el = match attr(el, "id") {
            Some(id) if !id.is_empty() => {
                html::find_by(form, |l| tag(l) == "label" && attr(l, "for") == Some(id))
            }
            _ => None,
        };
        let eltag = tag(el);
        let mut f = Map::new();
        f.insert("name".into(), json!(name));
        f.insert("key".into(), json!(key));
        f.insert("tag".into(), json!(eltag));
        let ty = attr(el, "type").filter(|t| !t.is_empty()).unwrap_or(eltag);
        f.insert("type".into(), json!(ty));
        f.insert("label".into(), or_null(clean_label(label_el)));
        f.insert("required".into(), json!(label_el.is_some_and(|l| has_class(l, "form-input__label--required"))));
        f.insert("disabled".into(), json!(has_attr(el, "disabled")));
        if eltag == "textarea" {
            f.insert("value".into(), json!(html::strings(el).collect::<String>().trim()));
        } else {
            f.insert("value".into(), json!(attr(el, "value")));
        }
        if eltag == "select" {
            let opts = html::find_all(el, &["option"]);
            let list: Vec<Value> = opts
                .iter()
                .map(|o| json!({"value": attr(*o, "value"), "text": txt(*o)}))
                .collect();
            f.insert("options".into(), Value::Array(list));
            let sel = opts.iter().find(|o| has_attr(**o, "selected")).or_else(|| opts.first());
            f.insert("value".into(), json!(sel.and_then(|o| attr(*o, "value"))));
        }
        fields.push(Value::Object(f));
    }
    let fp = html::find_by(form, |e| has_attr(e, "data-flatpickr"));
    let bounds = match fp {
        Some(e) => json_attr(attr_or_empty(e, "data-flatpickr"))?,
        None => json!({}),
    };
    let bound = |k: &str| bounds.get(k).cloned().unwrap_or(Value::Null);
    let file_inp = html::find_by(form, |e| tag(e) == "input" && attr(e, "type") == Some("file"));
    let file_label = html::select_one(form, ".file-input__label");
    let submit = html::find_by(form, |e| {
        tag(e) == "button" && attr(e, "type") == Some("submit") && attr(e, "name") == Some("payables_submission_id")
    });
    let banner = html::select_one(form, ".modal__alert");
    let intro = html::select_one(form, ".modal-expense__content > p");
    let hint = html::select_one(form, ".form-input__hint a[href]");
    let existing: Vec<Value> = html::select(form, ".table-file-input a[href]")
        .into_iter()
        .map(|a| json!({"name": txt(a), "href": attr(a, "href")}))
        .collect();
    let rates = html::find_by(form, |e| has_attr(e, "data-mileage-rates"))
        .and_then(|e| serde_json::from_str::<Value>(attr_or_empty(e, "data-mileage-rates")).ok());
    let attachments = match file_inp {
        Some(fi) => json!({
            "name": attr(fi, "name"),
            "label": or_null(clean_label(file_label)),
            "required": file_label.is_some_and(|l| html::select_one(l, ".form-input__required").is_some()),
            "multiple": has_attr(fi, "multiple"),
            "template": hint.and_then(|h| attr(h, "href")),
            "existing": existing,
        }),
        None => Value::Null,
    };
    let title = html::doc_select_one(&doc, "#modal-title").map(txt).unwrap_or_default();
    let submission_id = submit
        .and_then(|b| attr(b, "value"))
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()))
        .and_then(|v| v.parse::<i64>().ok());
    Ok(json!({
        "found": true,
        "title": or_null(title),
        "action": action,
        "method": method.map(|m| attr(m, "value").unwrap_or("").to_uppercase()).unwrap_or_else(|| "POST".into()),
        "project_id": m.as_ref().and_then(|m| m[1].parse::<i64>().ok()),
        "route": m.as_ref().map(|m| m[2].to_string()),
        "allowance_id": m.as_ref().and_then(|m| m.get(3)).and_then(|g| g.as_str().parse::<i64>().ok()),
        "model": model,
        "banner": or_null(banner.map(txt).unwrap_or_default()),
        "description": or_null(intro.map(txt).unwrap_or_default()),
        "date_min": bound("minDate"),
        "date_max": bound("maxDate"),
        "fields": fields,
        "attachments": attachments,
        "mileage_rates": rates,
        "submission_id": submission_id,
    }))
}

fn attr_or_empty<'a>(el: ElementRef<'a>, name: &str) -> &'a str {
    attr(el, name).unwrap_or("")
}

/// Labels of the read-only modal -> normalised keys.
const VIEW_KEYS: &[(&str, &str)] = &[
    ("Date of expense", "date"), ("Amount", "amount"), ("Daily amount", "amount"), ("Number of miles", "miles"),
    ("Mileage rate", "mileage_rate"), ("Per diem type", "per_diem_type"), ("Work location", "work_location"),
    ("Notes", "notes"), ("List kit items", "items"), ("Status", "status"), ("Reason", "reason"),
    ("Payment", "payment"), ("Wardrobe type", "wardrobe_type"), ("Units", "units"),
];

/// True if `el` is, or sits inside, one of the removed nodes.
fn under(el: ElementRef<'_>, removed: &[NodeId]) -> bool {
    removed.contains(&el.id()) || el.ancestors().any(|a| removed.contains(&a.id()))
}

/// `_txt` of an element after some descendants were decomposed.
fn txt_skipping(el: ElementRef<'_>, removed: &[NodeId]) -> String {
    if removed.is_empty() {
        return txt(el);
    }
    let mut parts = Vec::new();
    for n in el.descendants() {
        if let Some(t) = html::text_node(n) {
            if n.ancestors().any(|a| removed.contains(&a.id())) {
                continue;
            }
            let t = t.trim();
            if !t.is_empty() {
                parts.push(t.to_string());
            }
        }
    }
    html::squash(&parts.join(" "))
}

fn py_float(s: &str) -> Result<f64> {
    s.trim()
        .parse::<f64>()
        .map_err(|_| WbError::new("ValueError", format!("could not convert string to float: {}", pyrepr(s))))
}

/// The read-only allowance modal (`/u/projects/<id>/<route>/<aid>`) -> normalised dict.
/// Unknown label/value pairs are kept in `fields`.
pub fn parse_allowance_view(html_text: &str) -> Result<Value> {
    static NON_TAX: LazyLock<Regex> = LazyLock::new(|| re(r"\$([\d,.]+)\s*non-taxable"));
    static TAX: LazyLock<Regex> = LazyLock::new(|| re(r"\$([\d,.]+)\s*taxable"));
    static ATTACH: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)attach|receipt|log"));
    static VIEW: LazyLock<Regex> = LazyLock::new(|| re(r"^View\s+"));
    static NUM: LazyLock<Regex> = LazyLock::new(|| re(r"[\d.]+"));
    static CENTS: LazyLock<Regex> = LazyLock::new(|| re(r"([\d.]+)\s*cents"));

    let mut doc = html::parse(html_text);
    html::decompose(&mut doc, "script, style, svg");
    let root = doc.root_element();
    let title = html::doc_select_one(&doc, "#modal-title").map(txt).unwrap_or_default();
    let mut out = Map::new();
    out.insert("title".into(), or_null(title.clone()));
    out.insert(
        "type".into(),
        if title.is_empty() { Value::Null } else { json!(VIEW.replace(&title, "").to_string()) },
    );
    out.insert("fields".into(), json!({}));
    out.insert("attachments".into(), json!([]));
    out.insert("paystub".into(), Value::Null);
    out.insert("edit_url".into(), Value::Null);
    out.insert("delete_url".into(), Value::Null);
    // Python iterates a set here (random order); first-appearance order is used instead.
    for (_, k) in VIEW_KEYS {
        out.entry(k.to_string()).or_insert(Value::Null);
    }
    let mut removed: Vec<NodeId> = Vec::new();
    let mut fields = Map::new();
    let mut attachments: Vec<Value> = Vec::new();
    for table in html::find_all(root, &["table"]) {
        let ths = html::find_all(table, &["th"]);
        let tds = html::find_all(table, &["td"]);
        for (th, td) in ths.iter().zip(tds.iter()) {
            let label = txt_skipping(*th, &removed);
            let links: Vec<ElementRef> =
                html::find_all(*td, &["a"]).into_iter().filter(|a| has_attr(*a, "href")).collect();
            let hint = html::find_by(*td, |e| tag(e) == "p" && has_class(e, "form-input__hint"));
            if let Some(h) = hint {
                let split = html::txt_without(h, ".visually-hidden");
                removed.push(h.id());
                let nt = NON_TAX.find(&split);
                let rest = NON_TAX.replace_all(&split, "").to_string();
                let tx = TAX.find(&rest);
                out.insert("non_taxable".into(), json!(nt.and_then(|m| html::money(Some(m.as_str())))));
                out.insert("taxable_amount".into(), json!(tx.and_then(|m| html::money(Some(m.as_str())))));
            }
            let value = txt_skipping(*td, &removed);
            fields.insert(label.clone(), json!(value));
            if ATTACH.is_match(&label) && !links.is_empty() {
                for a in &links {
                    attachments.push(json!({"name": txt_skipping(*a, &removed), "href": attr(*a, "href")}));
                }
                continue;
            }
            let key = VIEW_KEYS.iter().find(|(l, _)| *l == label).map(|(_, k)| *k);
            if key == Some("payment") && !links.is_empty() {
                out.insert("paystub".into(), json!(attr(links[0], "href")));
            }
            if let Some(k) = key {
                out.insert(k.into(), or_null(value));
            }
        }
    }
    out.insert("fields".into(), Value::Object(fields));
    out.insert("attachments".into(), Value::Array(attachments));
    if let Some(Value::String(a)) = out.get("amount").cloned() {
        out.insert("amount".into(), json!(html::money(Some(&a))));
    }
    if let Some(Value::String(miles)) = out.get("miles").cloned() {
        let cleaned = miles.replace(',', "");
        let v = match NUM.find(&cleaned) {
            Some(m) => Some(py_float(m.as_str())?),
            None => None,
        };
        out.insert("miles".into(), json!(v));
    }
    if let Some(Value::String(rate)) = out.get("mileage_rate").cloned() {
        let v = match CENTS.captures(&rate) {
            Some(c) => Some(html::round_n(py_float(&c[1])? / 100.0, 4)),
            None => None,
        };
        out.insert("mileage_rate_per_mile".into(), json!(v));
    }
    let total = html::doc_select_one(&doc, ".modal-expense__amt");
    out.insert(
        "total".into(),
        match total {
            Some(t) => json!(html::money(Some(&txt_skipping(t, &removed)))),
            None => Value::Null,
        },
    );
    for a in html::find_all(root, &["a"]) {
        if under(a, &removed) {
            continue;
        }
        if let Some(href) = attr(a, "href") {
            if txt_skipping(a, &removed) == "Edit" && href.ends_with("/edit") {
                out.insert("edit_url".into(), json!(href));
            }
        }
    }
    for f in html::find_all(root, &["form"]) {
        let Some(action) = attr(f, "action") else { continue };
        let mth = html::find_by(f, |e| tag(e) == "input" && attr(e, "name") == Some("_method"));
        if mth.is_some_and(|m| attr(m, "value") == Some("delete")) {
            out.insert("delete_url".into(), json!(action));
        }
    }
    if out["delete_url"].as_str().is_none_or(str::is_empty) {
        let a = html::find_by(root, |e| {
            tag(e) == "a" && attr(e, "data-turbo-method") == Some("delete") && has_attr(e, "href") && !under(e, &removed)
        });
        if let Some(a) = a {
            out.insert("delete_url".into(), json!(attr(a, "href")));
        }
    }
    let editable = out["edit_url"].as_str().is_some_and(|s| !s.is_empty());
    out.insert("editable".into(), json!(editable));
    Ok(Value::Object(out))
}

/// '/u/projects/1/expenses/5/edit' -> {project_id, route, allowance_id, kind}.
pub fn allowance_ref(href: &str) -> Option<Value> {
    static R: LazyLock<Regex> = LazyLock::new(|| re(r"/u/projects/(\d+)/([a-z-]+)/(\d+)"));
    let m = R.captures(href)?;
    let route = &m[2];
    let known = KINDS.iter().any(|k| k.route == route);
    let kind = if known { kind_from_route(route, &HashMap::new()).ok() } else { None };
    Some(json!({"project_id": m[1].parse::<i64>().ok(), "route": route,
                "allowance_id": m[3].parse::<i64>().ok(), "kind": kind}))
}

// ── validation ───────────────────────────────────────────────────────────

fn positive(v: Option<f64>, what: &str) -> Result<Option<f64>> {
    match v {
        None => Ok(None),
        Some(x) if x <= 0.0 => Err(aerr(format!("{what} must be positive"))),
        Some(x) => Ok(Some(x)),
    }
}

/// Inputs of [`build_allowance`] (Python keyword arguments).
#[derive(Default, Clone)]
pub struct BuildOpts<'a> {
    pub units: Option<f64>,
    pub amount: Option<f64>,
    pub miles: Option<f64>,
    pub notes: Option<&'a str>,
    pub files: &'a [String],
    pub location: Option<&'a str>,
    pub week_start: Option<&'a str>,
    pub allow_missing_files: bool,
}

/// Validate one allowance/expense and return the values for Wrapbook's form.
///
/// `amount` is the amount per unit (the whole amount for `expense`); `units` is
/// usually days. Mileage takes `miles`; Wrapbook applies the production's rate.
/// Mileage needs a mileage log and `expense` needs a receipt (Wrapbook marks both
/// required); `allow_missing_files` downgrades that to a warning for previews.
pub fn build_allowance(kind: &str, date: &str, o: &BuildOpts<'_>) -> Result<Value> {
    let k = resolve_kind(kind)?;
    let spec = spec(k).unwrap();
    let d = parse_iso_date(date).ok_or_else(|| aerr(format!("date must be YYYY-MM-DD, got {}", pyrepr(date))))?;
    if let Some(ws) = o.week_start.filter(|w| !w.is_empty()) {
        let wsd = iso_date(ws)?;
        let diff = d.signed_duration_since(wsd).num_days();
        if !(0..=6).contains(&diff) {
            return Err(aerr(format!("{date} is outside this timecard's week ({ws} + 6 days)")));
        }
    }
    let mut warnings: Vec<String> = Vec::new();
    let mut notes = o.notes.unwrap_or("").trim().to_string();
    let (miles, units, unit_amount, total): (Value, Value, Value, Value);
    match spec.entry {
        Entry::Miles => {
            let Some(m) = positive(o.miles, "--miles")? else {
                return Err(aerr("mileage needs --miles"));
            };
            if o.units.is_some() || o.amount.is_some() {
                return Err(aerr("mileage takes --miles only; Wrapbook applies the production's mileage rate"));
            }
            if !notes.is_empty() {
                warnings.push("The mileage form has no notes field; --notes is ignored.".into());
                notes = String::new();
            }
            miles = json!(html::round2(m));
            units = Value::Null;
            unit_amount = Value::Null;
            total = Value::Null;
        }
        Entry::Amount => {
            let Some(a) = positive(o.amount, "--amount")? else {
                return Err(aerr(format!("{k} needs --amount")));
            };
            if !matches!(o.units, None | Some(1.0)) {
                return Err(aerr(format!("{k} has a single Amount; Wrapbook fixes units at 1")));
            }
            miles = Value::Null;
            units = json!(1);
            unit_amount = json!(html::round2(a));
            total = json!(html::round2(a));
        }
        Entry::Units => {
            let u = positive(Some(o.units.unwrap_or(1.0)), "--units")?.unwrap();
            if u != u.trunc() {
                return Err(aerr("--units must be a whole number (Wrapbook's Units field steps by 1)"));
            }
            let Some(a) = positive(o.amount, "--amount")? else {
                return Err(aerr(format!("{k} needs --amount (amount per unit)")));
            };
            let ui = u as i64;
            miles = Value::Null;
            units = json!(ui);
            unit_amount = json!(html::round2(a));
            total = json!(html::round2(a * ui as f64));
        }
    }
    let files: Vec<String> = o.files.iter().map(|p| abspath(p)).collect();
    for p in &files {
        if !Path::new(p).is_file() {
            return Err(aerr(format!("attachment not found: {p}")));
        }
    }
    if let Some(need) = spec.file_required {
        if files.is_empty() {
            let msg = format!("Wrapbook requires a {need} for {}; attach it with --file", spec.label.to_lowercase());
            if !o.allow_missing_files {
                return Err(aerr(msg));
            }
            warnings.push(format!("{msg} before saving."));
        }
    }
    if k == "kit" && notes.is_empty() && files.is_empty() {
        return Err(aerr("give the kit list (--notes) or attach an inventory file (--file)"));
    }
    Ok(json!({
        "kind": k, "label": spec.label, "route": spec.route, "model": spec.model, "date": date,
        "notes": notes, "location": o.location, "warnings": warnings,
        "miles": miles, "units": units, "unit_amount": unit_amount, "total": total,
        "files": files,
    }))
}

// ── reads (live) ─────────────────────────────────────────────────────────

pub fn new_form(wb: &mut Wrapbook, project_id: i64, submission_id: i64, week_start: &str, kind: &str, date: &str) -> Result<Value> {
    let path = new_form_path(project_id, submission_id, week_start, kind, date)?;
    let mut d = parse_allowance_form(&wb.get_html(&path, Some("modal_frame"))?)?;
    d["kind"] = json!(resolve_kind(kind)?);
    Ok(d)
}

pub fn show(wb: &mut Wrapbook, project_id: i64, kind: &str, allowance_id: i64) -> Result<Value> {
    let k = resolve_kind(kind)?;
    let route = spec(k).unwrap().route;
    let mut d = parse_allowance_view(&wb.get_html(&format!("/u/projects/{project_id}/{route}/{allowance_id}"), Some("modal_frame"))?)?;
    let m = d.as_object_mut().unwrap();
    m.insert("project_id".into(), json!(project_id));
    m.insert("route".into(), json!(route));
    m.insert("allowance_id".into(), json!(allowance_id));
    m.insert("kind".into(), json!(k));
    Ok(d)
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Every allowance row on a timecard, merged with the details from its view modal.
pub fn list_on_timecard(wb: &mut Wrapbook, project_id: i64, submission_id: i64) -> Result<Value> {
    let tc = crate::core::projects::timecard(wb, project_id, submission_id)?;
    let rows = match tc.get("allowances") {
        Some(Value::Array(a)) => a.clone(),
        _ => return Err(WbError::new("KeyError", "'allowances'")),
    };
    let mut out = Vec::new();
    for row in rows {
        let href = row.get("href").and_then(Value::as_str).unwrap_or("");
        let rf = allowance_ref(href);
        let mut item = Map::new();
        item.insert("row".into(), row.clone());
        if let Some(Value::Object(r)) = &rf {
            for (k, v) in r {
                item.insert(k.clone(), v.clone());
            }
        }
        if let Some(r) = &rf {
            let route = r["route"].as_str().unwrap_or("");
            if KINDS.iter().any(|k| k.route == route) {
                let view = parse_allowance_view(&wb.get_html(
                    &format!("/u/projects/{}/{}/{}", r["project_id"], route, r["allowance_id"]),
                    Some("modal_frame"),
                )?)?;
                if let Value::Object(v) = &view {
                    for (k, x) in v {
                        item.insert(k.clone(), x.clone());
                    }
                }
                if route == "meal-per-diems" && truthy(view.get("taxable_amount")) {
                    item.insert("kind".into(), json!("per-diem-taxable"));
                }
                let rtype = row.get("type").and_then(Value::as_str).unwrap_or("");
                if route == "wardrobes" && rtype.to_lowercase().contains("clean") {
                    item.insert("kind".into(), json!("wardrobe-cleaning"));
                }
            }
        }
        item.entry("type").or_insert_with(|| row.get("type").cloned().unwrap_or(Value::Null));
        if item.get("total").is_none_or(Value::is_null) {
            item.insert("total".into(), row.get("total").cloned().unwrap_or(Value::Null));
        }
        out.push(Value::Object(item));
    }
    Ok(Value::Array(out))
}

// ── write path (real form in a tab) ──────────────────────────────────────

const JS_FILL: &str = r#"
([action, model, v]) => {
  const form = document.querySelector(`form[action="${action}"]`);
  if (!form) return {error: 'form not found'};
  const q = n => form.querySelector(`[name="${model}${n}"]`);
  const fire = el => ['input', 'keyup', 'change'].forEach(t => el.dispatchEvent(new Event(t, {bubbles: true})));
  if (v.location) {
    const sel = q('[project_worker_location_id]');
    if (!sel) return {error: 'work location select not found'};
    const opt = [...sel.options].find(o => o.value === String(v.location) ||
      o.text.trim().toLowerCase().includes(String(v.location).toLowerCase()));
    if (!opt) return {error: `work location ${v.location} not offered; options: ` +
      [...sel.options].map(o => `${o.value}=${o.text.trim()}`).join(', ')};
    if (sel.tomselect) sel.tomselect.setValue(opt.value); else sel.value = opt.value;
    fire(sel);
  }
  const dateEl = q('[date]');
  if (!dateEl) return {error: 'date field not found'};
  const fp = dateEl._flatpickr || dateEl.closest('.flatpickr')?._flatpickr;
  if (fp) fp.setDate(v.date, true, 'Y-m-d'); else dateEl.value = v.date;
  fire(dateEl);
  if (dateEl.value !== v.date) return {error: `Wrapbook rejected date ${v.date} (field shows '${dateEl.value}')`};
  return {ok: true};
}
"#;

const JS_READ: &str = r#"
([action, model]) => {
  const form = document.querySelector(`form[action="${action}"]`);
  const fd = [...new FormData(form).entries()]
    .filter(([k]) => k !== 'authenticity_token')
    .map(([k, v]) => [k, v instanceof File ? (v.name ? `<file ${v.name} ${v.size}B>` : '') : v])
    .filter(([k, v]) => !(k.endsWith('[append_files][]') && v === ''));
  const val = n => form.querySelector(`[name="${model}${n}"]`)?.value ?? null;
  const disp = form.querySelector('[data-expense-target="amountTotalDisplay"]');
  const errors = [...form.querySelectorAll('.form-input__error, .form-input--error .form-input__hint, [role=alert]')]
    .map(e => e.innerText.trim()).filter(Boolean);
  return {form_data: fd, total_display: disp ? disp.innerText.trim() : null,
          mileage_rate: val('[detail_attributes][mileage_rate]'), mileage_amount: val('[amount]'),
          location: val('[project_worker_location_id]'), errors};
}
"#;

const SAVE_TIMEOUT: &str = "Save was clicked but Wrapbook did not answer in time. Check the timecard \
                            (`allowance list`) before trying again, or it may be added twice.";

const JS_CLICK_BTN: &str = "s => { const el = document.querySelector(s); el.scrollIntoView({block: 'center'}); el.click(); }";

const JS_AFTER: &str = r#"([action]) => { const f = document.querySelector(`form[action="${action}"]`);
                     return {url: location.href, still_open: !!(f && f.closest('dialog')?.open),
                       errors: f ? [...f.querySelectorAll('.form-input__error')].map(e => e.innerText.trim())
                                     .filter(Boolean) : []}; }"#;

#[allow(clippy::too_many_arguments)]
fn run_fill(tab: &mut Tab<'_>, spec: &Kind, action: &str, values: &Value, files: &[String], apply: bool,
            submitted: &mut bool) -> Result<Value> {
    let model = spec.model;
    let fsel = format!(r#"form[action="{action}"]"#);
    let named = |n: &str| format!(r#"{fsel} [name="{n}"]"#);
    if tab.count(&fsel)? == 0 {
        return Err(wb(format!("{} form not found. Is it enabled on this project?", spec.label)));
    }
    let res = tab.eval(
        JS_FILL,
        json!([action, model, {"date": values["date"], "location": values.get("location").cloned().unwrap_or(Value::Null)}]),
    )?;
    if truthy(res.get("error")) {
        return Err(wb(res["error"].as_str().unwrap_or("").to_string()));
    }
    let f64_of = |k: &str| values.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    if spec.entry == Entry::Miles {
        let sel = named(&format!("{model}[detail_attributes][mileage_count]"));
        tab.fill(&sel, &num(f64_of("miles")))?;
        tab.dispatch_event(&sel, "keyup")?;
    } else {
        if spec.entry == Entry::Units {
            tab.fill(&named(&format!("{model}[units]")), &num(f64_of("units")))?;
        }
        tab.fill(&named(&format!("{model}[unit_amount]")), &num(f64_of("unit_amount")))?;
    }
    let notes_sel = named(&format!("{model}[notes]"));
    if tab.count(&notes_sel)? > 0 {
        let n = values.get("notes").and_then(Value::as_str).unwrap_or("");
        tab.fill(&notes_sel, n)?;
    }
    if !files.is_empty() {
        tab.set_input_files(&format!(r#"{fsel} input[type=file][name="{model}[append_files][]"]"#), files)?;
    }
    let read = tab.eval(JS_READ, json!([action, model]))?;
    let form_data = read["form_data"].clone();
    let date_key = format!("{model}[date]");
    let mut fd: HashMap<String, Value> = HashMap::new();
    for pair in form_data.as_array().cloned().unwrap_or_default() {
        let k = pair[0].as_str().unwrap_or("");
        if !k.ends_with("[]") {
            fd.insert(k.to_string(), pair[1].clone());
        }
    }
    if fd.get(&date_key) != Some(&values["date"]) {
        let shown = match fd.get(&date_key) {
            Some(Value::String(s)) => pyrepr(s),
            Some(other) => crate::ctx::pystr(other),
            None => "None".into(),
        };
        return Err(wb(format!("date did not stick: {shown}")));
    }
    let mut result = Map::new();
    result.insert("kind".into(), json!(spec.key));
    result.insert("form_action".into(), json!(action));
    result.insert("method".into(), json!("POST"));
    result.insert("form_data".into(), form_data);
    result.insert("total_display".into(), read["total_display"].clone());
    result.insert("location_id".into(), read["location"].clone());
    result.insert("applied".into(), json!(false));
    if spec.entry == Entry::Miles {
        result.insert("mileage_rate".into(), read["mileage_rate"].clone());
        result.insert("mileage_amount".into(), json!(html::money(read["mileage_amount"].as_str())));
    }
    if apply {
        *submitted = true;
        let btn = format!(r#"{fsel} button[type=submit][name="payables_submission_id"]"#);
        if tab.count(&btn)? == 0 {
            return Err(wb(format!("Element not found on the page: {btn}")));
        }
        // Wrapbook updates the page via Turbo without navigating, so wait for the form's own response
        // (a rails `_method` form goes out as POST). Never retried once clicked.
        let status = match tab.act_and_wait_save(JS_CLICK_BTN, json!(btn), action, Duration::from_secs(120)) {
            Ok(s) => s,
            Err(e) if e.message.contains("TimeoutError") => return Err(wb(SAVE_TIMEOUT)),
            Err(e) => return Err(e),
        };
        if status >= 400 {
            let after = tab.eval(JS_AFTER, json!([action]))?;
            let errors: Vec<&str> = after["errors"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            return Err(wb(if errors.is_empty() {
                format!("Wrapbook rejected the allowance (HTTP {status}); nothing was saved")
            } else {
                format!("Wrapbook rejected the allowance (HTTP {status}): {}", errors.join("; "))
            }));
        }
        let after = tab.eval(JS_AFTER, json!([action]))?;
        let errors: Vec<&str> = after["errors"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        if !errors.is_empty() {
            return Err(wb(format!("Wrapbook rejected the allowance: {}", errors.join("; "))));
        }
        result.insert("applied".into(), json!(true));
        result.insert("after_url".into(), after["url"].clone());
    }
    Ok(Value::Object(result))
}

/// Fill Wrapbook's own new-allowance form in a tab and return its FormData.
///
/// `values` comes from [`build_allowance`]. Nothing is saved unless `apply` is set,
/// which clicks the modal's Save button. Page-load timeouts are retried, but never once
/// Save was clicked.
#[allow(clippy::too_many_arguments)]
pub fn fill_allowance(wbk: &mut Wrapbook, project_id: i64, submission_id: i64, week_start: &str, kind: &str,
                      values: &Value, files: Option<&[String]>, apply: bool) -> Result<Value> {
    let k = resolve_kind(kind)?;
    let spec = spec(k).unwrap();
    let action = format!("/u/projects/{project_id}/{}", spec.route);
    let files: Vec<String> = match files {
        Some(f) => f.to_vec(),
        None => values
            .get("files")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
    };
    let date = values["date"].as_str().unwrap_or("");
    let path = new_form_path(project_id, submission_id, week_start, k, date)?;
    let mut submitted = false;
    let mut attempt = 0;
    loop {
        let r = (|| -> Result<Value> {
            let mut tab = wbk.tab(&path)?;
            run_fill(&mut tab, spec, &action, values, &files, apply, &mut submitted)
        })();
        match r {
            Err(e) if e.message.contains("TimeoutError") => {
                // Retry only page loads; never re-run once Save has been clicked.
                if submitted {
                    return Err(wb(SAVE_TIMEOUT));
                }
                if attempt == 2 {
                    return Err(wb(format!("Wrapbook did not load the form in time: {path}")));
                }
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// Distinct kinds enabled on a timecard form's `allowance_types` (query params from each URL).
pub fn query_of(url: &str) -> HashMap<String, String> {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    let q = q.split('#').next().unwrap_or("");
    let mut out = HashMap::new();
    for (k, v) in url::form_urlencoded::parse(q.as_bytes()) {
        if v.is_empty() {
            continue; // parse_qs drops blank values
        }
        out.entry(k.into_owned()).or_insert_with(|| v.into_owned());
    }
    out
}
