//! Regressions found by tools/parity.py (Python parsers vs Rust), plus the hidden `debug` group.
//! Synthetic markup only.

use serde_json::{Value, json};
use std::process::Command;
use wrapbook_cli::core::{account, parse};
use wrapbook_cli::html;

/// bs4 leaves strings inside <template> out of get_text(); html5ever keeps them in the tree.
#[test]
fn template_text_is_not_page_text() {
    let page = r#"<html><body><div class="modal">
        <p>Date of expense</p><p>Nov 3, 2026</p>
        <p>List kit items</p><p>Monitor</p><p>Cables</p>
        <div><template id="turbo-confirm-template"><dialog><h2><slot name="title"></slot></h2>
          <button><slot name="cancel">Cancel</slot></button><button><slot name="ok">OK</slot></button>
        </dialog></template></div>
        </div></body></html>"#;
    let kit = parse::parse_kit_rental(page);
    assert_eq!(kit["items"], json!("Monitor\nCables"));
    let doc = html::soup(page);
    assert!(!html::txt(html::root(&doc)).contains("Cancel"));
    assert!(!html::lines(html::root(&doc)).iter().any(|l| l == "OK"));
}

/// html5ever always adds an empty <head>; lxml doesn't for fragments, so `find_all(recursive=False)`
/// walks from <html> straight into <body>.
#[test]
fn empty_head_is_not_a_child() {
    let frag = r#"<form id="form_payables_submission_77" action="/x"><p>Alex Sample</p><p>Nov 2, 2026</p><p>Please fix Tuesday</p></form>"#;
    let notes = account::parse_notes(frag);
    assert_eq!(notes.as_array().unwrap().len(), 1);
    assert_eq!(notes[0]["id"], json!(77));
    assert_eq!(notes[0]["time"], json!("Nov 2, 2026"));

    let doc = html::parse("<p>x</p>");
    let kids: Vec<_> = html::children(html::root(&doc)).iter().map(|e| html::tag(*e).to_string()).collect();
    assert_eq!(kids, vec!["body"]);
    // A real <head> still counts.
    let doc = html::parse("<html><head><title>t</title></head><body><p>x</p></body></html>");
    assert_eq!(html::children(html::root(&doc)).len(), 2);
}

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
}

#[test]
fn debug_parse_prints_parser_json() {
    let dir = tempfile_dir();
    let f = dir.join("page.html");
    std::fs::write(&f, r#"<div data-wb--pagination--component-total-pages-value="4"></div>"#).unwrap();
    let out = bin().args(["debug", "parse", "total_pages", f.to_str().unwrap()]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), json!(4));

    let out = bin().args(["debug", "parse", "no_such_parser", f.to_str().unwrap()]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));

    let out = bin().args(["--json", "debug", "parsers"]).output().unwrap();
    let list: Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = list.as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    for n in ["parse_projects", "parse_paystub", "parse_invites", "steps", "parse_crewcall_report", "pcard_links"] {
        assert!(names.contains(&n), "{n} missing");
    }
    // Hidden from the top-level help.
    let help = bin().arg("--help").output().unwrap();
    assert!(!String::from_utf8_lossy(&help.stdout).contains("debug"));
    let _ = std::fs::remove_dir_all(dir);
}

fn tempfile_dir() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("wb-parity-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Wrapbook keeps onboarding's Next disabled until the worker ticks a perjury certification. The CLI
/// must refuse (naming the checkbox) instead of ticking it, clicking, or waiting for a navigation.
#[test]
fn onboarding_refuses_disabled_next() {
    use wrapbook_cli::core::onboarding::next_blocked;
    let blocked = json!({"has_submit": true, "submit_disabled": true, "unticked": [
        {"name": "worker[confirm_accurate]", "label": "I certify the above is true", "required": true}]});
    let msg = next_blocked(&blocked).expect("must refuse");
    assert!(msg.contains("I certify the above is true"), "{msg}");
    assert!(msg.contains("worker[confirm_accurate]"), "{msg}");
    assert!(msg.contains("tick it yourself"), "{msg}");
    let unlabelled = json!({"submit_disabled": true, "unticked": [{"name": "worker[x]", "label": ""}]});
    assert!(next_blocked(&unlabelled).unwrap().contains("worker[x]"));
    assert!(next_blocked(&json!({"submit_disabled": true, "unticked": []})).is_some());
    let ok = json!({"has_submit": true, "submit_disabled": false, "unticked": [{"name": "worker[news]", "label": "News"}]});
    assert_eq!(next_blocked(&ok), None);
    // The probe never changes the page: no click/check calls.
    let js = wrapbook_cli::core::onboarding::JS_NEXT_STATE;
    assert!(!js.contains(".click(") && !js.contains("checked =") && !js.contains("requestSubmit"));
}
