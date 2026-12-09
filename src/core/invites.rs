//! Pending project invites (/u/pending-invites). Accepting is a GET to /invites/<token>/accept.
//! Port of wrapbook_cli/core/invites.py.

use crate::backend::{Wrapbook, rel};
use crate::err;
use crate::error::Result;
use crate::html::{self as h};
use serde_json::{Map, Value, json};

/// Parse the invite cards. Uses a plain parse (no script/style stripping), like the Python original.
pub fn parse_invites(html: &str) -> Value {
    let doc = h::parse(html);
    let root = h::root(&doc);
    let mut out = Vec::new();
    for form in h::find_all_attr_re(root, "form", "action", &h::re(r"^/invites/[^/]+/accept$")) {
        let Some(card) = h::parent_by(form, |e| h::has_class(e, "card-next")) else { continue };
        let action = h::attr_or(form, "action");
        let token = action.split('/').nth(2).unwrap_or("");
        let channel = h::find_by(form, |e| h::tag(e) == "input" && h::attr(e, "name") == Some("channel"))
            .map(|i| h::attr(i, "value").unwrap_or("in_app"))
            .unwrap_or("in_app");
        let mut item = Map::new();
        item.insert("token".into(), json!(token));
        item.insert("company".into(), json!(h::txt_opt(h::select_one(card, ".card-next__header h2"))));
        item.insert("project".into(), json!(h::txt_opt(h::select_one(card, ".card-next__header h3"))));
        item.insert("job_title".into(), json!(h::txt_opt(h::select_one(card, "h4"))));
        for k in ["dates", "deal", "rate", "kit_rate"] {
            item.insert(k.into(), Value::Null);
        }
        item.insert("accept_path".into(), json!(format!("{action}?channel={channel}")));
        for label in h::select(card, "p.text-body-12-semibold") {
            let key = h::txt(label).to_lowercase();
            let mut vals: Vec<String> = Vec::new();
            let mut sib = h::next_sibling(label, "p");
            while let Some(s) = sib {
                if h::has_class(s, "text-body-12-semibold") {
                    break;
                }
                let tx = h::txt(s);
                if !tx.is_empty() {
                    vals.push(tx);
                }
                sib = h::next_sibling(s, "p");
            }
            if key.contains("date") {
                item.insert("dates".into(), vals.first().map(|v| json!(v)).unwrap_or(Value::Null));
            } else if key.contains("job") {
                for v in vals {
                    let after_colon = || v.split_once(':').map(|x| x.1.trim().to_string()).unwrap_or_default();
                    if v.starts_with("Rate:") {
                        item.insert("rate".into(), json!(after_colon()));
                    } else if v.to_lowercase().starts_with("kit/box") {
                        item.insert("kit_rate".into(), json!(after_colon()));
                    } else if item["deal"].is_null() {
                        item.insert("deal".into(), json!(v));
                    }
                }
            }
        }
        out.push(Value::Object(item));
    }
    Value::Array(out)
}

pub fn pending(wb: &mut Wrapbook) -> Result<Value> {
    Ok(parse_invites(&wb.get_html("/u/pending-invites", None)?))
}

/// The one invite matching a token or part of its project/company name.
pub fn find(invites: &Value, key: &str) -> Result<Value> {
    let k = key.to_lowercase();
    let hits: Vec<&Value> = invites
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|i| {
            i["token"].as_str() == Some(key)
                || i["project"].as_str().unwrap_or("").to_lowercase().contains(&k)
                || i["company"].as_str().unwrap_or("").to_lowercase().contains(&k)
        })
        .collect();
    if hits.len() != 1 {
        return Err(err!(
            "ValueError",
            "{} pending invites match {}; use the token from `invite list`",
            hits.len(),
            crate::core::account::pyrepr_str(key)
        ));
    }
    Ok(hits[0].clone())
}

/// Open the accept link in a tab (this IS the acceptance) and report where Wrapbook lands.
pub fn accept(wb: &mut Wrapbook, invite: &Value) -> Result<Value> {
    let path = invite["accept_path"].as_str().unwrap_or("").to_string();
    let mut tab = wb.tab(&path)?;
    let url = tab.url()?;
    let text = tab.eval_expr("(document.querySelector('main') || document.body).innerText.slice(0, 1500)")?;
    let project_id = h::re(r"/u/projects/(\d+)").captures(&url).and_then(|m| m[1].parse::<i64>().ok());
    Ok(json!({"accepted": true, "landed_on": rel(&url), "project_id": project_id, "page_excerpt": text}))
}
