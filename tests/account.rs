//! Account, paid sick leave, timecard notes and project contacts (offline tests only).
//! Synthetic markup shaped like Wrapbook's pages: fake people, fake numbers.

use serde_json::{Value, json};
use std::process::Command;
use wrapbook_cli::core::account as acct;

const WORKER_HTML: &str = r####"
<main><div class="profile__info"><h1 class="profile__name">Pat Q Example</h1>
<div class="profile__subtext"><div class="worker-details">
 <p class="email pii">pat@example.test</p>
 <p class="phone pii">(555) 010-4321</p>
 <p class="address pii">1 Test St, Springfield, OR 97401-0000, US</p>
 <p class="ssn">SSN: <span class="pii">***-**-6789</span></p>
 <p class="dob pii">DOB: January 2, 1990</p>
</div></div></div>
<a href="/u/worker/edit">Edit personal tax information</a>
<table class="table-three-column">
<tr><th>Loan-Out Info</th><td>Loan out information to be completed.</td><td><a href="/u/worker/loan-out/edit">Add</a></td></tr>
<tr><th>Payment Method</th><td>Direct deposit: Checking acct - *************5555</td><td><a href="https://app.wrapbook.com/u/worker/ach/1/edit">Edit</a></td></tr>
<tr><th>End of Year Tax Forms</th><td>Your W-2 and 1099 forms will be delivered digitally</td><td><a href="/u/worker/edit">Edit</a></td></tr></table>
<table><tr><th>Paid Sick Leave</th><td>Track &amp; submit your Paid Sick Time benefit</td><td><a href="/u/worker/paid-time-off">View</a></td></tr></table>
</main>"####;

const USER_HTML: &str = r####"
<main><table>
<tr><th>Name</th><td><span class="pii">Pat Example</span></td><td><a href="/user/edit">Edit</a></td></tr>
<tr><th>Role(s)</th><td></td><td></td></tr>
<tr><th>Emails</th><td><div class="table-three-column__stack-contents"><div class="flex">
 <span class="pii">pat@example.test</span><div><button class="badge">Primary</button></div></div></div></td></tr>
<tr><th>Phone</th><td>5550104321</td><td><a href="/user/edit">Edit</a></td></tr>
<tr><th>Multi-factor authentication</th><td></td><td><a href="/user/mfa_auth0s">Edit</a></td></tr>
<tr><th>Saved signature</th><td>Saved on Apr 1, 2026 9:00AM</td><td>Remove</td></tr>
</table></main>"####;

const SUBSCRIPTIONS_HTML: &str = r####"
<main><form action="/user/subscriptions" method="post"><input type="hidden" name="_method" value="patch">
<div class="form-group form-group--switches"><header class="form-group__header"><p>Project Notifications</p></header>
 <input type="hidden" name="subscriptions_form[project_ended_reminder]" value="0">
 <input type="checkbox" checked id="sf_a" name="subscriptions_form[project_ended_reminder]" value="1">
 <label for="sf_a">Automated reminders to submit timecards</label></div>
<div class="form-group form-group--switches"><header class="form-group__header"><p>Marketing Emails</p></header>
 <input type="hidden" name="subscriptions_form[marketing]" value="0">
 <input type="checkbox" id="sf_b" name="subscriptions_form[marketing]" value="1">
 <label for="sf_b">Marketing</label></div>
<button type="submit">Save</button></form></main>"####;

const FILES_HTML: &str = r####"
<main><div class="tabs"><div role="tablist">
 <button role="tab" aria-controls="p1">Requests</button><button role="tab" aria-controls="p2">Shared Files</button></div>
 <div role="tabpanel" id="p1"><div class="grid"><div>You have no file requests</div></div></div>
 <div role="tabpanel" id="p2"><table><tr><th>Name</th><th>Shared on</th></tr>
  <tr><td><a href="/u/files/uploads/9">paystub-fix.pdf</a></td><td>Nov 2, 2026</td></tr></table></div>
</div></main>"####;

const PTO_HTML: &str = r####"
<main><div class="main-content__inner"><h1>Paid Sick Time Overview</h1>
<h4>Acme Films LLC</h4>
<div class="flex"><div class="metric-block"><p class="metric-block__label">Accrued YTD</p><p class="metric-block__metric">4.5 hrs</p></div>
<div class="metric-block"><p class="metric-block__label">Total Available</p><p class="metric-block__metric">2.5 hrs</p></div>
<div class="metric-block"><p class="metric-block__label">Pending</p><p class="metric-block__metric">1 hrs</p></div>
<div class="metric-block"><p class="metric-block__label">Used YTD</p><p class="metric-block__metric">1 hrs</p></div></div>
<ul><li><details class="accordion"><summary><div class="form-row"><div><p>Test Spot</p></div>
 <p>Used To-Date: 1 hrs | Pending: 1 hrs</p>
 <div><a data-tippy-content="Policy note" href="/u/projects/111/paid-time-off/new">Submit Sick Time</a></div></div></summary>
 <div class="accordion__content"><table class="wb-table--pto-requests"><thead><tr><th>Date</th><th>Rate</th><th>Hours (per day)</th><th>Status</th><th></th></tr></thead>
 <tbody><tr><td>Oct 3, 2026</td><td>$90.00/hr</td><td>1</td><td>Approved</td><td></td></tr>
 <tr><td>Oct 9, 2026</td><td>$90.00/hr</td><td>1</td><td>Pending</td><td></td></tr></tbody></table></div></details></li>
<li><details class="accordion"><summary><div class="form-row"><div><p>Old Shoot</p><span class="badge">Wrapped</span></div>
 <p>Used To-Date: 0 hrs | Pending: 0 hrs</p><div></div></div></summary>
 <div class="accordion__content"><div class="card-empty-state"><h2>No items found</h2></div><table><tbody></tbody></table></div></details></li></ul>
<h4>Other Co</h4>
<div class="flex"><div class="metric-block"><p class="metric-block__label">Accrued YTD</p><p class="metric-block__metric">0 hrs</p></div></div>
<div class="card-empty-state"><h2 class="card-empty-state__title">No active projects</h2>
 <p class="card-empty-state__message">There are no active projects for this company with a paid sick leave policy.</p></div>
<details class="accordion"><summary>Inactive Companies (1)</summary><div class="accordion__content">
 <details class="accordion"><summary><div class="form-row"><p>Gone Co</p><p>Total Accrued: 3 hrs | Used: 2 hrs</p></div></summary>
 <div class="accordion__content"><table><tbody><tr><td>Gone Project</td><td>Total Accrued: 3 hrs | Used: 2 hrs</td></tr></tbody></table></div></details>
</div></details>
</div></main>"####;

const PTO_FORM_HTML: &str = r####"
<turbo-frame id="modal_frame"><form action="/u/projects/111/paid-time-off" method="post">
<input type="hidden" name="authenticity_token" value="tok">
<div class="modal-expense__project-name">Test Spot</div>
<select name="payable_paid_time_off_request[project_worker_location_id]"><option value="77">1 Stage Rd, LA, CA</option></select>
<input type="hidden" name="payable_paid_time_off_request[rate_id]" value="88">
<div class="flatpickr" data-flatpickr='{"dateFormat":"Y-m-d","wrap":true,"minDate":"2026-10-01","maxDate":"2026-10-31"}'>
 <input name="payable_paid_time_off_request[date]" type="text" value="2026-10-15"></div>
<input name="payable_paid_time_off_request[detail_attributes][hours]" type="number" max="24" min="0" value="0">
<turbo-frame id="available_hours"><div class="modal-pto-request__available-time-amount">2.50 hrs</div></turbo-frame>
<turbo-frame id="policy_details"><div class="metric-block"><p class="metric-block__label">Accrual maximum</p><p class="metric-block__metric">48 hrs</p></div></turbo-frame>
<textarea name="payable_paid_time_off_request[notes]" maxlength="500"></textarea>
<input type="file" name="payable_paid_time_off_request[append_files][]">
<button class="button button--secondary" type="submit">Cancel</button><button class="button" type="submit">Submit</button>
</form></turbo-frame>"####;

const NOTES_DRAWER_OPEN: &str = r####"
<turbo-frame id="drawer_frame"><div class="drawer"><div class="drawer__main">
<turbo-frame id="notes_payables_submission_5" loading="lazy" src="/u/projects/1/submissions/5/notes">Loading notes...</turbo-frame></div>
<div class="drawer__footer"><form action="/u/projects/1/submissions/5/notes" method="post">
<input type="hidden" name="authenticity_token" value="t"><textarea name="payables_note[body]"></textarea>
<button type="submit">Submit</button></form></div></div></turbo-frame>"####;

const NOTES_DRAWER_PAID: &str = r####"
<turbo-frame id="drawer_frame"><div class="drawer"><div class="drawer__main">
<turbo-frame id="notes_payables_submission_6" loading="lazy" src="/u/projects/1/submissions/6/notes">Loading notes...</turbo-frame></div>
<div class="drawer__footer"><div class="inline-banner"><h3 class="inline-banner__title">This timecard has been paid so notes are read-only</h3></div></div></div></turbo-frame>"####;

const NOTES_EMPTY: &str = r####"<turbo-frame id="notes_payables_submission_5"><div class="inline-banner"><div class="inline-banner__text">No notes to display</div></div></turbo-frame>"####;

const NOTES_FILLED: &str = r####"<turbo-frame id="notes_payables_submission_5">
<div id="payables_note_901" class="payable-note"><strong>Sam Coordinator</strong><time datetime="2026-11-20T10:00">Nov 20, 2026</time><p>Please fix Tuesday's meal.</p></div>
<div id="payables_note_902" class="payable-note"><strong>Pat Example</strong><time datetime="2026-11-20T11:00">Nov 20, 2026</time><p>Fixed, thanks.</p></div>
</turbo-frame>"####;

const DETAILS_HTML: &str = r####"
<main><title>Test Spot | Wrapbook</title><div id="project_worker_actions_dropdown"><ul>
<li><a href="mailto:coord@example.test">Email project contact</a></li>
<li><a data-turbo-frame="modal_frame" href="/u/projects/111/representation_request/new">Request to add an agent</a></li></ul></div>
<table><tr><th>Week ending</th></tr></table></main>"####;

const AGENT_FORM: &str = r####"<turbo-frame id="modal_frame"><form action="/u/projects/111/representation_request" method="post">
<input type="hidden" name="authenticity_token" value="t"><input name="representation_request[agent_email]" type="email"></form></turbo-frame>"####;

// ── masking ──────────────────────────────────────────────────────────────

#[test]
fn last4_and_masks() {
    assert_eq!(acct::last4(Some("***-**-6789")).as_deref(), Some("6789"));
    assert_eq!(acct::last4(Some("12")), None);
    assert_eq!(acct::mask_ssn(Some("123-45-6789")).as_deref(), Some("***-**-6789"));
    assert_eq!(
        acct::mask_digits(Some("Checking acct - *************5555")).as_deref(),
        Some("Checking acct - ****5555")
    );
    assert_eq!(acct::mask_digits(Some("Account 123456789")).as_deref(), Some("Account ****6789"));
    assert_eq!(acct::mask_digits(Some("Your W-2 and 1099 forms")).as_deref(), Some("Your W-2 and 1099 forms"));
    assert_eq!(acct::mask_digits(None), None);
}

#[test]
fn worker_header_masks_pii() {
    let h = acct::parse_worker_header(WORKER_HTML);
    assert_eq!(h["name"], "Pat Q Example");
    assert_eq!(h["ssn"], "***-**-6789");
    assert_eq!(h["phone_last4"], "4321");
    assert_eq!(h["address_on_file"], true);
    assert_eq!(h["address_state"], "OR");
    assert_eq!(h["dob_on_file"], true);
    let dumped = h.to_string();
    for bad in ["1990", "January", "Test St", "010-"] {
        assert!(!dumped.contains(bad), "{bad} leaked");
    }
    let keys: Vec<&str> = h.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["name", "email", "phone_last4", "address_on_file", "address_state", "ssn", "dob_on_file"]);
}

#[test]
fn worker_links_and_masked_items() {
    let links = acct::parse_worker_links(WORKER_HTML);
    assert_eq!(links["personal_tax_info"], "/u/worker/edit");
    assert_eq!(links["payment_method"], "/u/worker/ach/1/edit");
    assert_eq!(links["paid_sick_leave"], "/u/worker/paid-time-off");
    // parse_worker_profile belongs to another module; mask a synthetic items map directly.
    let items = acct::masked_profile_items(&json!({
        "Payment Method": "Direct deposit: Checking acct - *************5555", "Other": null}));
    assert!(items["Payment Method"].as_str().unwrap().ends_with("****5555"));
    assert!(!items["Payment Method"].as_str().unwrap().contains("*****5555"));
    assert_eq!(items["Other"], Value::Null);
}

#[test]
fn user_settings() {
    let u = acct::parse_user_settings(USER_HTML);
    assert_eq!(u["name"], "Pat Example");
    assert_eq!(u["emails"], json!([{"email": "pat@example.test", "primary": true}]));
    assert_eq!(u["phone_last4"], "4321");
    assert_eq!(u["roles"], Value::Null);
    assert_eq!(u["saved_signature"], "Saved on Apr 1, 2026 9:00AM");
    assert_eq!(u["mfa_settings"], "/user/mfa_auth0s");
}

// ── notifications, support files ─────────────────────────────────────────

#[test]
fn notification_settings() {
    let n = acct::parse_notification_settings(SUBSCRIPTIONS_HTML);
    assert_eq!(
        n,
        json!([
            {"group": "Project Notifications", "key": "project_ended_reminder",
             "label": "Automated reminders to submit timecards", "enabled": true},
            {"group": "Marketing Emails", "key": "marketing", "label": "Marketing", "enabled": false},
        ])
    );
}

#[test]
fn support_files() {
    let f = acct::parse_support_files(FILES_HTML);
    assert_eq!(f["requests"]["items"], json!([]));
    assert_eq!(f["requests"]["empty_message"], "You have no file requests");
    assert_eq!(
        f["shared_files"]["items"],
        json!([{"Name": "paystub-fix.pdf", "Shared on": "Nov 2, 2026", "href": "/u/files/uploads/9"}])
    );
    assert_eq!(f["shared_files"]["empty_message"], Value::Null);
}

// ── paid sick leave ──────────────────────────────────────────────────────

#[test]
fn parse_sick_leave() {
    let d = acct::parse_sick_leave(PTO_HTML);
    let cos = d["companies"].as_array().unwrap();
    assert_eq!(cos.len(), 2);
    let (acme, other) = (&cos[0], &cos[1]);
    assert_eq!(acme["company"], "Acme Films LLC");
    assert_eq!(
        [&acme["accrued_ytd"], &acme["total_available"], &acme["pending"], &acme["used_ytd"]],
        [&json!(4.5), &json!(2.5), &json!(1.0), &json!(1.0)]
    );
    let (spot, old) = (&acme["projects"][0], &acme["projects"][1]);
    assert_eq!(spot["project_id"], 111);
    assert_eq!(spot["request_url"], "/u/projects/111/paid-time-off/new");
    assert_eq!(spot["request_note"], "Policy note");
    assert_eq!((&spot["used_to_date"], &spot["pending"]), (&json!(1.0), &json!(1.0)));
    let hist: Vec<(Value, Value, Value)> = spot["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| (h["date"].clone(), h["hours"].clone(), h["status"].clone()))
        .collect();
    assert_eq!(
        hist,
        vec![
            (json!("Oct 3, 2026"), json!(1.0), json!("Approved")),
            (json!("Oct 9, 2026"), json!(1.0), json!("Pending"))
        ]
    );
    assert_eq!(old["status"], "Wrapped");
    assert_eq!(old["request_url"], Value::Null);
    assert_eq!(old["history"], json!([]));
    assert_eq!(other["projects"], json!([]));
    assert!(other["message"].as_str().unwrap().contains("no active projects"));
    assert_eq!(
        d["inactive_companies"],
        json!([{"company": "Gone Co", "total_accrued": 3.0, "used": 2.0,
                "projects": [{"project": "Gone Project", "total_accrued": 3.0, "used": 2.0}]}])
    );
}

#[test]
fn parse_sick_leave_form() {
    let f = acct::parse_sick_leave_form(PTO_FORM_HTML).unwrap();
    assert_eq!(f["action"], "/u/projects/111/paid-time-off");
    assert_eq!(f["work_locations"], json!([{"id": "77", "label": "1 Stage Rd, LA, CA"}]));
    assert_eq!(f["rate_id"], "88");
    assert_eq!(f["min_date"], "2026-10-01");
    assert_eq!(f["max_date"], "2026-10-31");
    assert_eq!(f["max_hours"], json!(24.0));
    assert_eq!(f["available_hours"], json!(2.5));
    assert_eq!(f["notes_max_length"], 500);
    assert_eq!(f["policy"], json!({"Accrual maximum": "48 hrs"}));
    let fields = f["fields"].as_array().unwrap();
    assert!(fields.contains(&json!("payable_paid_time_off_request[detail_attributes][hours]")));
    assert!(!fields.contains(&json!("authenticity_token")));
}

#[test]
fn check_sick_request() {
    let f = acct::parse_sick_leave_form(PTO_FORM_HTML).unwrap();
    assert!(acct::check_sick_request(&f, "2026-10-10", 2.0).is_empty());
    let probs = acct::check_sick_request(&f, "2026-11-02", 3.0);
    assert!(probs.iter().any(|p| p.contains("after the latest")));
    assert!(probs.iter().any(|p| p.contains("available")));
    assert!(acct::check_sick_request(&f, "2026-09-30", 1.0).iter().any(|p| p.contains("before the earliest")));
    assert_eq!(acct::check_sick_request(&f, "10/10/2026", 1.0), vec!["Date '10/10/2026' is not YYYY-MM-DD"]);
    assert!(acct::check_sick_request(&f, "2026-10-10", 0.0).contains(&"Hours must be more than 0".to_string()));
}

#[test]
fn sick_leave_form_missing() {
    let e = acct::parse_sick_leave_form("<turbo-frame id='modal_frame'></turbo-frame>").unwrap_err();
    assert_eq!(e.kind, "AccountError");
}

// ── notes ────────────────────────────────────────────────────────────────

#[test]
fn notes_drawer_open_and_paid() {
    let o = acct::parse_notes_drawer(NOTES_DRAWER_OPEN);
    assert_eq!(o["can_add"], true);
    assert_eq!(o["form_action"], "/u/projects/1/submissions/5/notes");
    assert_eq!(o["form_fields"], json!(["payables_note[body]"]));
    assert_eq!(o["list_src"], "/u/projects/1/submissions/5/notes");
    assert_eq!(o["list_frame"], "notes_payables_submission_5");
    let p = acct::parse_notes_drawer(NOTES_DRAWER_PAID);
    assert_eq!(p["can_add"], false);
    assert_eq!(p["read_only_reason"], "This timecard has been paid so notes are read-only");
}

#[test]
fn parse_notes() {
    assert_eq!(acct::parse_notes(NOTES_EMPTY), json!([]));
    let n = acct::parse_notes(NOTES_FILLED);
    assert_eq!(n[0]["id"], 901);
    assert_eq!(n[1]["id"], 902);
    assert_eq!(n[0]["author"], "Sam Coordinator");
    assert_eq!(n[0]["time"], "2026-11-20T10:00");
    assert_eq!(n[0]["body"], "Please fix Tuesday's meal.");
}

#[test]
fn notes_count() {
    assert_eq!(acct::parse_notes_count(r#"<a href="/u/projects/1/submissions/5/notes_drawer">View notes (3)</a>"#), Some(3));
    assert_eq!(acct::parse_notes_count(r#"<a href="/u/projects/1/submissions/5/notes_drawer"> Add note </a>"#), Some(0));
    assert_eq!(acct::parse_notes_count("<main>no button</main>"), None);
}

// ── contacts ─────────────────────────────────────────────────────────────

#[test]
fn project_contacts() {
    let c = acct::parse_project_contacts(DETAILS_HTML);
    assert_eq!(c["contacts"], json!([{"role": "Email project contact", "email": "coord@example.test"}]));
    assert_eq!(c["agent_request_url"], "/u/projects/111/representation_request/new");
    assert_eq!(
        acct::parse_agent_request_form(AGENT_FORM),
        json!({"action": "/u/projects/111/representation_request", "fields": ["representation_request[agent_email]"]})
    );
    assert_eq!(acct::parse_agent_request_form("<p/>"), json!({}));
}

#[test]
fn python_repr_helpers() {
    assert_eq!(acct::pyrepr_str("it's"), "\"it's\"");
    assert_eq!(acct::pyrepr(&json!([{"id": "77", "n": null, "ok": true}])), "[{'id': '77', 'n': None, 'ok': True}]");
}

// ── CLI (offline: no browser is reachable, session in a temp dir) ────────

fn run_cli(args: &[&str]) -> (i32, String, String) {
    let dir = tempfile_dir();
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

fn tempfile_dir() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("wbcli-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn cli_apply_blocked_until_writes_verified() {
    let (code, out, err) = run_cli(&["notes", "add", "hello", "--timecard", "5", "--project", "1", "--apply"]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.contains("not been verified"), "{err}");
    let (code, _, err) =
        run_cli(&["sick-leave", "request", "--date", "2026-10-10", "--hours", "1", "--project", "1", "--apply"]);
    assert_eq!(code, 2);
    assert!(err.contains("not been verified"), "{err}");
}

#[test]
fn cli_global_dry_run_overrides_apply() {
    // --dry-run turns --apply off before the write gate: the run proceeds to the (unreachable) browser, exit 1.
    let (code, _, err) = run_cli(&["--dry-run", "notes", "add", "x", "--timecard", "5", "--project", "1", "--apply"]);
    assert_eq!(code, 1);
    assert!(!err.contains("not been verified"), "{err}");
    assert!(err.contains("not running"), "{err}");
}

#[test]
fn cli_groups_registered() {
    for args in [
        ["account", "--help"],
        ["sick-leave", "--help"],
        ["notes", "--help"],
        ["project", "--help"],
    ] {
        let (code, out, _) = run_cli(&args);
        assert_eq!(code, 0);
        let want: &[&str] = match args[0] {
            "account" => &["show", "notifications", "support-files"],
            "sick-leave" => &["show", "request"],
            "notes" => &["list", "add"],
            _ => &["contacts"],
        };
        for w in want {
            assert!(out.contains(w), "{} missing {w}: {out}", args[0]);
        }
    }
}
