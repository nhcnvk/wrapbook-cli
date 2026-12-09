//! Contractor invoices, PCards, agent requests, invites and the onboarding step parser (offline tests only).
//! Synthetic markup shaped like Wrapbook's pages (no real data).

use serde_json::{Value, json};
use std::process::Command;
use wrapbook_cli::core::{invites, invoices as inv, onboarding};

const HEADER_HTML: &str = r####"
<main><div class="main-content__inner"><header class="page-header">
 <div class="page-header__text"><h1 class="page-header__title">Test Feature</h1>
  <p class="page-header__description">Acme Films LLC</p></div>
 <div id="page-header__actions"><div id="project_worker_actions_dropdown"><ul>
  <li class="dropdown-menu__item"><button>View allowances</button></li>
  <li class="dropdown-menu__item"><a href="mailto:prod@example.com">Email project contact</a></li>
  <li class="dropdown-menu__item"><a data-turbo-frame="modal_frame" href="/u/projects/111/representation_request/new">Request to add an agent</a></li>
 </ul></div></div>
 <div class="page-header__metrics" id="project_worker_metrics">
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Start/end dates</span></p><p class="metric-block__metric">Jan 2 - 6, 2026</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Role</span></p><p class="metric-block__metric">1st AC</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Rate</span></p><p class="metric-block__metric">Invoice based payment</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Payday</span><button><span>Show tooltip</span></button></p><p class="metric-block__metric">Contact your production</p></div>
  <div class="metric-block"><p class="metric-block__label"><span class="metric-block__label-text">Department</span></p><p class="metric-block__metric">Camera</p></div>
 </div></header></div></main>"####;

fn employee_header_html() -> String {
    HEADER_HTML.replace("Invoice based payment", "$900 / 10-hour day").replace(
        r#"<li class="dropdown-menu__item"><a data-turbo-frame="modal_frame" href="/u/projects/111/representation_request/new">Request to add an agent</a></li>"#,
        "",
    ) + r#"<script>{"allowedText":["This worker has an agent for this deal"]}</script><p>This worker has an agent for this deal</p>"#
}

const INVOICE_HTML: &str = r####"
<main><div class="flash">W-9 form required for kit rentals</div>
<header class="page-header"><h1 class="page-header__title">My Timecard</h1>
 <p class="page-header__description">Enter expenses for the week of work.</p></header>
<div class="dropdown"><button data-tracking-id="timecard.worker-week-selector" type="button">
 <span class="dropdown__button-text">Jan 10, 2026 <span class="badge badge--success">Paid</span></span></button>
 <ul><li><a href="/u/projects/111/submissions/502">Jan 17, 2026 <span class="badge">Draft</span></a></li>
 <li><a aria-current="true" href="/u/projects/111/submissions/501">Jan 10, 2026 <span class="badge">Paid</span></a></li></ul></div>
<details class="accordion"><summary>Deal summary</summary><div class="accordion__content"><span>Contractor, 1st AC, Non-Union,
      Invoice based payment</span></div></details>
<table><tr><th>Date</th><th>Type</th><th>Units</th><th>Status</th><th>Payment</th><th>Total amount</th><th></th></tr>
<tr><td>Jan 05</td><td>Other expense</td><td>1</td><td>Paid</td><td>Completed</td><td>$12.50</td><td><a href="/u/projects/111/expenses/9001">View</a></td></tr>
<tr><td>Jan 05</td><td>Kit/box fee</td><td>2</td><td>Paid</td><td>Completed</td><td>$1,000.00</td><td><a href="/u/projects/111/kit-rentals/9002">View</a></td></tr>
</table></main>"####;

const ITEM_HTML: &str = r####"
<turbo-frame id="modal_frame"><dialog class="modal"><h2 id="modal-title">View Other expense</h2>
<span id="versioned_details_payable_expense_9001">
<table class="table-modal-expense"><thead><tr><th>Date of expense</th><th>Amount</th></tr></thead>
 <tbody><tr><td>Jan 05, 2026</td><td>$12.50</td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Work location</th></tr></thead><tbody><tr><td>Stage 1, Testville</td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Attached receipts</th></tr></thead><tbody><tr><td><p><a href="/rails/active_storage/blobs/redirect/x/receipt.jpg">receipt.jpg</a></p></td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Notes</th></tr></thead><tbody><tr><td>Parking</td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Status</th></tr></thead><tbody><tr><td><span class="badge">Paid</span></td></tr></tbody></table>
<table class="table-modal-expense"><thead><tr><th>Payment</th></tr></thead><tbody><td><a href="/u/worker/worker_payments/7001/paystub">#00007001</a></td></tbody></table>
</span><div class="modal__footer"><p class="modal-expense__total">Total amount</p><p class="modal-expense__amt">$12.50</p></div>
</dialog></turbo-frame>"####;

const NEW_FORM_HTML: &str = r####"
<turbo-frame id="modal_frame"><form action="/u/projects/111/submissions" id="form_payables_submission" method="post">
<input name="authenticity_token" type="hidden" value="tok"/><dialog><h2 id="modal-title">New timecard</h2>
<select id="payables_submission_start_date" name="start_date">
 <option selected="selected" value="2026-01-11">Jan 17, 2026</option><option value="2026-01-04">Jan 10, 2026</option></select>
<button data-action="click->wb--modal--component#close" type="submit">Cancel</button>
<button data-tracking-id="timecard.worker-new-create" type="submit">Create new timecard</button></dialog></form></turbo-frame>"####;

const AGENT_FORM_HTML: &str = r####"
<turbo-frame id="modal_frame"><form action="/u/projects/111/representation_request" method="post">
<input name="authenticity_token" type="hidden" value="tok"/><dialog><h2 id="modal-title">Request to add agent</h2>
<div class="modal__content"><p>We'll notify the production company to invite your agent to Wrapbook.</p>
<input id="representation_request_agent_email" name="representation_request[agent_email]" required="required" type="email"/></div>
<button data-action="click->wb--modal--component#close" type="submit">Cancel</button>
<button type="submit">Notify production company</button></dialog></form></turbo-frame>"####;

const NAV_HTML: &str = r####"<nav><a href="/u/projects">My projects</a><a href="/u/worker/payments">My payments</a>
<a href="/u/worker">Settings</a></nav>"####;

// ── parsers ──────────────────────────────────────────────────────────────

#[test]
fn is_invoice_based() {
    assert!(inv::is_invoice_based(&json!({"rate": "Invoice based payment"})));
    assert!(inv::is_invoice_based(&json!({"rate": null, "deal": "Contractor, 1st AC, Non-Union, Invoice based payment"})));
    assert!(!inv::is_invoice_based(&json!({"rate": "$900/10-hour day", "deal": "Employee, 1st AC, Non-Union"})));
    assert!(!inv::is_invoice_based(&json!({})));
}

#[test]
fn project_header() {
    let h = inv::parse_project_header(HEADER_HTML);
    assert_eq!(
        (&h["name"], &h["company"], &h["role"], &h["rate"]),
        (&json!("Test Feature"), &json!("Acme Films LLC"), &json!("1st AC"), &json!("Invoice based payment"))
    );
    assert_eq!(h["dates"], "Jan 2 - 6, 2026");
    assert_eq!(h["payday"], "Contact your production");
    assert_eq!(h["agent_request_path"], "/u/projects/111/representation_request/new");
    assert!(h["actions"].as_array().unwrap().contains(&json!("Request to add an agent")));
    assert_eq!(h["has_agent"], false);
    assert!(inv::is_invoice_based(&h));
}

#[test]
fn header_without_agent_link() {
    let h = inv::parse_project_header(&employee_header_html());
    assert_eq!(h["agent_request_path"], Value::Null);
    assert_eq!(h["has_agent"], true);
    assert!(!inv::is_invoice_based(&h));
}

#[test]
fn invoice() {
    let d = inv::parse_invoice(INVOICE_HTML, Some(501));
    assert_eq!(d["week_ending"], "Jan 10, 2026");
    assert_eq!(d["status"], "Paid");
    assert_eq!(d["deal"], "Contractor, 1st AC, Non-Union, Invoice based payment");
    assert_eq!(d["invoice_based"], true);
    assert_eq!(d["description"], "Enter expenses for the week of work.");
    let got: Vec<(Value, Value, Value)> = d["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["kind"].clone(), i["item_id"].clone(), i["total"].clone()))
        .collect();
    assert_eq!(
        got,
        vec![(json!("expenses"), json!(9001), json!(12.5)), (json!("kit-rentals"), json!(9002), json!(1000.0))]
    );
    assert_eq!(d["items"][1]["units"], "2");
    assert_eq!(d["items_total"], json!(1012.5));
    assert_eq!(d["notices"], json!(["W-9 form required for kit rentals"]));
}

#[test]
fn invoice_week_falls_back_to_link() {
    let html = INVOICE_HTML.replace(r#"data-tracking-id="timecard.worker-week-selector""#, "");
    assert_eq!(inv::parse_invoice(&html, Some(502))["week_ending"], "Jan 17, 2026");
}

#[test]
fn empty_invoice() {
    let d = inv::parse_invoice("<main><p>nothing</p></main>", None);
    assert_eq!(d["items"], json!([]));
    assert_eq!(d["items_total"], json!(0));
    assert_eq!(d["week_ending"], Value::Null);
}

#[test]
fn item() {
    let d = inv::parse_item(ITEM_HTML);
    assert_eq!(d["type"], "Other expense");
    assert_eq!(d["date"], "Jan 05, 2026");
    assert_eq!(d["amount"], json!(12.5));
    assert_eq!(d["notes"], "Parking");
    assert_eq!(d["attachments"], json!(["receipt.jpg"]));
    assert_eq!(d["status"], "Paid");
    assert_eq!(d["payment"], "#00007001");
    assert_eq!(d["payment_id"], 7001);
    assert_eq!(d["total"], json!(12.5));
    assert_eq!(d["work_location"], "Stage 1, Testville");
}

#[test]
fn new_invoice_form() {
    let d = inv::parse_new_invoice_form(NEW_FORM_HTML);
    assert_eq!(d["available"], true);
    assert_eq!(d["action"], "/u/projects/111/submissions");
    assert_eq!(d["method"], "POST");
    assert_eq!(d["fields"], json!(["start_date"]));
    assert_eq!(
        d["weeks"],
        json!([
            {"start_date": "2026-01-11", "week_ending": "Jan 17, 2026", "selected": true},
            {"start_date": "2026-01-04", "week_ending": "Jan 10, 2026", "selected": false},
        ])
    );
    assert_eq!(
        inv::parse_new_invoice_form("<p>no form</p>"),
        json!({"available": false, "action": null, "weeks": []})
    );
}

#[test]
fn agent_form() {
    let d = inv::parse_agent_form(AGENT_FORM_HTML);
    assert_eq!(d["available"], true);
    assert_eq!(d["action"], "/u/projects/111/representation_request");
    assert_eq!(d["field"], "representation_request[agent_email]");
    assert_eq!(d["required"], true);
    assert_eq!(d["buttons"], json!(["Cancel", "Notify production company"]));
    assert_eq!(inv::parse_agent_form("<p/>"), json!({"available": false}));
}

#[test]
fn pcard_links() {
    assert_eq!(inv::pcard_links(NAV_HTML), json!([]));
    let found = inv::pcard_links(&format!("{NAV_HTML}<a href=\"/u/worker/pcard_transactions\">PCard</a>"));
    assert_eq!(found, json!([{"text": "PCard", "href": "/u/worker/pcard_transactions"}]));
}

#[test]
fn bad_email_rejected_before_browser() {
    let e = inv::check_agent_email("not-an-email").unwrap_err();
    assert_eq!(e.kind, "InvoiceError");
    assert_eq!(e.message, "Not an email address: 'not-an-email'");
    assert!(inv::check_agent_email("a@example.com").is_ok());
}

// ── invites and onboarding (invented data) ───────────────────────────────

const INVITES_HTML: &str = r####"
<main><div class="card-next">
 <div class="card-next__header"><h2>Example Pictures</h2><h3>Fake Feature</h3></div>
 <h4>Gaffer</h4>
 <form action="/invites/tok123abc/accept" method="get"><input type="hidden" name="channel" value="email"></form>
 <p class="text-body-12-semibold">Dates</p><p>Jan 5 - Feb 6, 2027</p>
 <p class="text-body-12-semibold">Job</p><p>Contractor, Non-Union</p><p>Rate: $500 / 10-hour day</p><p>Kit/box rental: $50 / day</p>
</div>
<div class="not-a-card"><form action="/invites/orphan/accept"></form></div></main>"####;

#[test]
fn parse_invites() {
    let v = invites::parse_invites(INVITES_HTML);
    assert_eq!(
        v,
        json!([{
            "token": "tok123abc", "company": "Example Pictures", "project": "Fake Feature", "job_title": "Gaffer",
            "dates": "Jan 5 - Feb 6, 2027", "deal": "Contractor, Non-Union", "rate": "$500 / 10-hour day",
            "kit_rate": "$50 / day", "accept_path": "/invites/tok123abc/accept?channel=email"
        }])
    );
    let found = invites::find(&v, "fake").unwrap();
    assert_eq!(found["token"], "tok123abc");
    let e = invites::find(&v, "nomatch").unwrap_err();
    assert_eq!(e.kind, "ValueError");
    assert!(e.message.starts_with("0 pending invites match 'nomatch'"));
}

#[test]
fn onboarding_steps() {
    let html = r####"<nav><a href="/u/worker-onboarding/w/42/personal-details/edit">1. Personal details</a>
<a href="/u/worker-onboarding/w/42/startwork">2. Startwork</a>
<a href="/u/worker-onboarding/w/42/startwork">2. Startwork again</a>
<a href="/u/worker-onboarding/w/42/review">Review</a><a href="/elsewhere">3. Elsewhere</a></nav>"####;
    assert_eq!(
        onboarding::steps(html),
        json!([
            {"step": "1. Personal details", "href": "/u/worker-onboarding/w/42/personal-details/edit"},
            {"step": "2. Startwork", "href": "/u/worker-onboarding/w/42/startwork"},
        ])
    );
}

// ── CLI (offline: no browser is reachable, session in a temp dir) ────────

fn run_cli(args: &[&str]) -> (i32, String, String) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("wbcli-inv-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(args)
        .env("WRAPBOOK_CLI_HOME", &dir)
        .env("WRAPBOOK_CLI_SESSION", dir.join("session.json"))
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .env_remove("WRAPBOOK_ALLOW_UNVERIFIED")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn cli_groups_registered() {
    let cases: [(&str, &[&str]); 5] = [
        ("invoice", &["list", "show", "download", "weeks", "new"]),
        ("pcard", &["status"]),
        ("agent", &["request"]),
        ("invite", &["list", "accept"]),
        ("onboarding", &["flow", "confirm-details"]),
    ];
    for (g, subs) in cases {
        let (code, out, _) = run_cli(&[g, "--help"]);
        assert_eq!(code, 0, "{g}");
        for s in subs {
            assert!(out.contains(s), "{g} missing {s}: {out}");
        }
    }
}

#[test]
fn cli_apply_is_gated() {
    for args in [
        vec!["invoice", "new", "2026-01-04", "--project", "111", "--apply"],
        vec!["agent", "request", "a@example.com", "--project", "111", "--apply"],
        vec!["invite", "accept", "x", "--apply"],
        vec!["onboarding", "confirm-details", "42", "--apply"],
    ] {
        let (code, _, err) = run_cli(&args);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains("not been verified"), "{err}");
    }
}

#[test]
fn cli_global_dry_run_overrides_apply() {
    let (code, _, err) = run_cli(&["--dry-run", "invoice", "new", "2026-01-04", "--project", "111", "--apply"]);
    assert_eq!(code, 1);
    assert!(!err.contains("not been verified"), "{err}");
    assert!(err.contains("not running"), "{err}");
}
