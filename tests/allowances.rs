//! Allowances/expenses beyond kit fees: offline tests on synthetic markup (port of
//! tests/test_allowances_ext.py; the live E2E tests need a logged-in Chrome and are not ported).

use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;
use wrapbook_cli::commands::allowances::{crewcall_mileage, mileage_log_csv};
use wrapbook_cli::core::allowances::{self as ax, BuildOpts};

const REQ: &str = r#"<span class="form-input__required"><span class="visually-hidden">This field is required</span></span>"#;

fn mileage_form() -> String {
    format!(
        r#"
<turbo-frame id="modal_frame"><form class="modal-expense" action="/u/projects/111/mileages" method="post">
<input type="hidden" name="authenticity_token" value="tok">
<dialog class="modal"><div class="modal__inner">
 <div class="modal__header"><h2 id="modal-title">Add Mileage</h2></div>
 <div class="modal__alert"><p>Mileage reimbursement is <strong>NOT taxable</strong>.</p></div>
 <div class="modal__content"><div class="modal-expense__content">
  <p>A Mileage expense is payment for miles driven.</p>
  <label class="form-input__label form-input__label--required" for="loc">Work location{REQ}</label>
  <input type="text" disabled readonly value="">
  <select id="loc" name="payable_mileage[project_worker_location_id]">
    <option value="10">Springfield, ZZ, US</option><option value="11">Shelbyville, ZZ, US</option></select>
  <label class="form-input__label form-input__label--required" for="mileage_date">Date of expense{REQ}</label>
  <div class="flatpickr" data-flatpickr='{{"dateFormat":"Y-m-d","wrap":true,"minDate":"2026-11-14","maxDate":"2026-11-20"}}'>
   <input id="mileage_date" name="payable_mileage[date]" type="text" value="2026-11-20"></div>
  <input type="hidden" name="payable_mileage[rate_id]" value="5">
  <label class="form-input__label form-input__label--required" for="cnt">Number of miles{REQ}</label>
  <input id="cnt" type="text" name="payable_mileage[detail_attributes][mileage_count]">
  <label class="form-input__label" for="mileage_rate">Standard mileage rate</label>
  <input id="mileage_rate" disabled data-mileage-rates='{{"default":"70.0","sag_aftra":30.0}}'
         name="payable_mileage[detail_attributes][mileage_rate]" value="0.700">
  <label class="form-input__label" for="mileage_amount">Total amount</label>
  <input id="mileage_amount" disabled name="payable_mileage[amount]" value="0.00">
  <div class="file-input"><div class="file-input__label">Mileage log{REQ}</div>
   <input type="hidden" name="payable_mileage[append_files][]" value="">
   <input type="file" multiple name="payable_mileage[append_files][]"></div>
  <p class="form-input__hint"><a href="https://static.example/mileage.pdf">Download template</a></p>
 </div></div>
 <div class="modal__footer"><button type="submit" name="payables_submission_id" value="501">Save</button></div>
</div></dialog></form></turbo-frame>"#
    )
}

fn per_diem_form() -> String {
    format!(
        r#"
<form class="modal-expense" action="/u/projects/111/meal-per-diems" method="post">
 <h2 id="modal-title">Add Per diem</h2>
 <label class="form-input__label form-input__label--required" for="d">Date of expense{REQ}</label>
 <div data-flatpickr='{{"minDate":"2026-11-14","maxDate":"2026-11-20"}}'><input id="d" name="payable_meal_per_diem[date]" value="2026-11-20"></div>
 <label class="form-input__label form-input__label--required" for="u">Units{REQ}<button type="button"><span class="visually-hidden">More information</span></button></label>
 <input id="u" type="number" step="1" min="1" name="payable_meal_per_diem[units]" value="1">
 <label class="form-input__label form-input__label--required" for="a">Amount per unit{REQ}</label>
 <input id="a" type="text" name="payable_meal_per_diem[unit_amount]" value="0.0">
 <label class="form-input__label" for="t">Per Diem Type</label>
 <select id="t" name="payable_meal_per_diem[per_diem_type]"><option selected value="Meals &amp; Incidentals">Meals &amp; Incidentals</option></select>
 <input type="hidden" name="payable_meal_per_diem[detail_attributes][taxable]" value="true">
 <label class="form-input__label" for="n">Notes</label><textarea id="n" name="payable_meal_per_diem[notes]"></textarea>
 <div class="file-input"><div class="file-input__label">Attachments</div>
  <input type="file" name="payable_meal_per_diem[append_files][]"></div>
 <button type="submit" name="payables_submission_id" value="501">Save</button>
</form>"#
    )
}

const EDIT_FORM: &str = r#"
<form class="modal-expense" action="/u/projects/111/expenses/77" method="post">
 <input type="hidden" name="_method" value="patch"><h2 id="modal-title">Edit Expense</h2>
 <input name="payable_expense[date]" value="2026-11-02"><input type="hidden" name="payable_expense[units]" value="1">
 <input name="payable_expense[unit_amount]" value="12.5"><textarea name="payable_expense[notes]">Parking</textarea>
 <button type="submit" name="payables_submission_id" value="502">Save</button></form>"#;

type Row<'a> = &'a [(&'a str, &'a str)];

fn view(title: &str, rows: &[Row], footer_total: &str, extra: &str) -> String {
    let tables: String = rows
        .iter()
        .map(|r| {
            let ths: String = r.iter().map(|(h, _)| format!("<th>{h}</th>")).collect();
            let tds: String = r.iter().map(|(_, v)| format!("<td>{v}</td>")).collect();
            format!(
                r#"<table class="table-modal-expense"><thead><tr>{ths}</tr></thead><tbody><tr>{tds}</tr></tbody></table>"#
            )
        })
        .collect();
    format!(
        r#"<turbo-frame id="modal_frame"><dialog class="modal"><h2 id="modal-title">{title}</h2><div class="modal__content"><span>{tables}</span></div><div class="modal__footer"><div><p class="modal-expense__total">Total amount</p><p class="modal-expense__amt">{footer_total}</p></div>{extra}</div></dialog></turbo-frame>"#
    )
}

fn mileage_view() -> String {
    view(
        "View Mileage",
        &[
            &[("Date of expense", "Feb 25, 2026"), ("Number of miles", "111.0 miles")],
            &[
                ("Mileage rate", "67.0 cents / mile"),
                ("Mileage log attachment", r#"<p><a href="/rails/active_storage/blobs/redirect/x/log.pdf">log.pdf</a></p>"#),
            ],
            &[("Work location", "1 Test St, Springfield, ZZ, US")],
            &[("Status", "Paid")],
            &[("Payment", r#"<a href="/u/worker/worker_payments/42/paystub">#00000042</a>"#)],
        ],
        "$74.37",
        "",
    )
}

fn per_diem_view() -> String {
    view(
        "View Per diem",
        &[
            &[
                ("Date of expense", "Aug 28, 2026"),
                ("Daily amount", r#"$60.00<p class="form-input__hint">$40.00 non-taxable <button><span class="visually-hidden">%{amount} non-taxable</span></button><br>$20.00 taxable</p>"#),
            ],
            &[("Per diem type", "Meals &amp; Incidentals")],
            &[("Notes", "Travel day")],
            &[("Status", "Submitted")],
            &[("Payment", "Not processed")],
        ],
        "$60.00",
        "",
    )
}

fn declined_view() -> String {
    view(
        "View Other expense",
        &[
            &[("Date of expense", "Oct 31, 2026"), ("Amount", "$1,025.00")],
            &[("Notes", "Camera rental")],
            &[("Status", "Declined")],
            &[("Reason", "<p>Duplicate entry.</p>")],
            &[("Payment", "Not processed")],
        ],
        "$1,025.00",
        r#"<a href="/u/projects/111/expenses/77/edit">Edit</a><form action="/u/projects/111/expenses/77" method="post"><input type="hidden" name="_method" value="delete"><button>Delete</button></form>"#,
    )
}

const MILEAGE_CSV: &str = "JOB NAME,PROD. COMPANY,
Spot,Acme,

SHOOT DAY 01,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/16/26,,0.0,8:00 AM,1:00 PM,1:30 PM,0.5,7:30 PM,7:30 PM,0.0,7:30 PM,0.0

CHARGEABLE MILEAGE,,RATE PER MILE:,0.70
START LOCATION,END LOCATION,MILES,INCOME
Home,Stage,6.5,4.55
Stage,Home,6.6,4.62
TOTAL:,,13.1,9.17

SHOOT DAY 02,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/17/26,,0.0,7:00 AM,12:00 PM,1:00 PM,1.0,6:00 PM,6:30 PM,0.5,9:00 PM,0.0
";

fn tmpdir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("wbcli-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn by_key(f: &Value) -> HashMap<String, Value> {
    f["fields"].as_array().unwrap().iter().map(|x| (x["key"].as_str().unwrap().to_string(), x.clone())).collect()
}

// ── kinds ────────────────────────────────────────────────────────────────

#[test]
fn resolve_kind() {
    for (raw, kind) in [
        ("mileage", "mileage"), ("mileages", "mileage"), ("Other", "expense"), ("meal_per_diems", "per-diem"),
        ("cell-phone-allowances", "cell-phone"), ("Living Allowance", "living"), ("kit-rentals", "kit"),
    ] {
        assert_eq!(ax::resolve_kind(raw).unwrap(), kind, "{raw}");
    }
}

#[test]
fn resolve_kind_unknown() {
    let e = ax::resolve_kind("yacht").unwrap_err();
    assert_eq!(e.kind, "AllowanceError");
    assert!(e.message.starts_with("unknown allowance kind 'yacht'; choose from per-diem, per-diem-taxable"));
}

#[test]
fn kind_from_route_query() {
    let q = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
    assert_eq!(ax::kind_from_route("meal-per-diems", &q("taxable", "true")).unwrap(), "per-diem-taxable");
    assert_eq!(ax::kind_from_route("meal-per-diems", &HashMap::new()).unwrap(), "per-diem");
    assert_eq!(ax::kind_from_route("wardrobes", &q("wardrobe_type", "cleaning")).unwrap(), "wardrobe-cleaning");
    assert_eq!(ax::kind_from_route("wardrobes", &q("wardrobe_type", "allowance")).unwrap(), "wardrobe");
}

#[test]
fn new_form_path() {
    let p = ax::new_form_path(111, 501, "2026-11-14", "wardrobe-cleaning", "2026-11-18").unwrap();
    assert!(p.starts_with("/u/projects/111/wardrobes/new?"));
    assert!(p.contains("date=2026-11-18&end_date=2026-11-18&payables_submission_id=501&start_date=2026-11-14"));
    assert!(p.ends_with("wardrobe_type=cleaning"));
}

// ── build_allowance ──────────────────────────────────────────────────────

#[test]
fn build_units_kind() {
    let v = ax::build_allowance(
        "living",
        "2026-11-18",
        &BuildOpts { units: Some(3.0), amount: Some(45.556), notes: Some(" hotel "), ..Default::default() },
    )
    .unwrap();
    assert_eq!(v["units"], json!(3));
    assert_eq!(v["unit_amount"], json!(45.56));
    assert_eq!(v["total"], json!(136.67));
    assert_eq!(v["notes"], json!("hotel"));
    assert_eq!(v["model"], "payable_living_allowance");
    assert!(v["miles"].is_null());
}

#[test]
fn build_defaults_one_unit() {
    let v = ax::build_allowance("cell-phone", "2026-11-18", &BuildOpts { amount: Some(10.0), ..Default::default() }).unwrap();
    assert_eq!(v["units"], 1);
}

#[test]
fn build_expense() {
    let d = tmpdir("expense");
    let r = d.join("receipt.pdf");
    std::fs::write(&r, b"%PDF").unwrap();
    let files = vec![r.to_string_lossy().into_owned()];
    let v = ax::build_allowance("expense", "2026-11-18", &BuildOpts { amount: Some(12.5), files: &files, ..Default::default() }).unwrap();
    assert_eq!(v["units"], json!(1));
    assert_eq!(v["total"], json!(12.5));
    assert_eq!(v["files"], json!(files));
}

#[test]
fn build_mileage() {
    let d = tmpdir("mileage");
    let log = d.join("log.pdf");
    std::fs::write(&log, b"x").unwrap();
    let files = vec![log.to_string_lossy().into_owned()];
    let v = ax::build_allowance("mileage", "2026-11-18", &BuildOpts { miles: Some(42.456), files: &files, ..Default::default() }).unwrap();
    assert_eq!(v["miles"], 42.46);
    assert!(v["total"].is_null() && v["unit_amount"].is_null());
}

#[test]
fn build_mileage_without_log_warns_only_when_allowed() {
    let e = ax::build_allowance("mileage", "2026-11-18", &BuildOpts { miles: Some(10.0), ..Default::default() }).unwrap_err();
    assert!(e.message.contains("mileage log"));
    let v = ax::build_allowance(
        "mileage",
        "2026-11-18",
        &BuildOpts { miles: Some(10.0), allow_missing_files: true, ..Default::default() },
    )
    .unwrap();
    assert!(v["warnings"][0].as_str().unwrap().contains("mileage log"));
}

#[test]
fn build_mileage_notes_dropped() {
    let v = ax::build_allowance(
        "mileage",
        "2026-11-18",
        &BuildOpts { miles: Some(5.0), notes: Some("x"), allow_missing_files: true, ..Default::default() },
    )
    .unwrap();
    assert_eq!(v["notes"], "");
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("no notes")));
}

#[test]
fn build_rejects() {
    let missing = vec!["/nonexistent/x.pdf".to_string()];
    let o = BuildOpts::default;
    let cases: Vec<(&str, &str, BuildOpts, &str)> = vec![
        ("meal", "2026-11-18", o(), "needs --amount"),
        ("meal", "2026-11-18", BuildOpts { amount: Some(-5.0), ..o() }, "positive"),
        ("meal", "2026-11-18", BuildOpts { amount: Some(5.0), units: Some(1.5), ..o() }, "whole number"),
        ("meal", "11/18/2026", BuildOpts { amount: Some(5.0), ..o() }, "YYYY-MM-DD"),
        ("meal", "2026-11-21", BuildOpts { amount: Some(5.0), week_start: Some("2026-11-14"), ..o() }, "outside"),
        ("meal", "2026-11-13", BuildOpts { amount: Some(5.0), week_start: Some("2026-11-14"), ..o() }, "outside"),
        ("mileage", "2026-11-18", o(), "needs --miles"),
        ("mileage", "2026-11-18", BuildOpts { miles: Some(5.0), amount: Some(1.0), ..o() }, "--miles only"),
        ("expense", "2026-11-18", BuildOpts { amount: Some(5.0), units: Some(2.0), allow_missing_files: true, ..o() }, "units at 1"),
        ("expense", "2026-11-18", BuildOpts { amount: Some(5.0), ..o() }, "receipt"),
        ("car", "2026-11-18", BuildOpts { amount: Some(5.0), files: &missing, ..o() }, "not found"),
        ("kit", "2026-11-18", BuildOpts { amount: Some(5.0), ..o() }, "kit list"),
    ];
    for (kind, date, opts, msg) in cases {
        let e = ax::build_allowance(kind, date, &opts).unwrap_err();
        assert_eq!(e.kind, "AllowanceError", "{kind} {date}");
        assert!(e.message.contains(msg), "{kind} {date}: {} !~ {msg}", e.message);
    }
}

// ── parsers ──────────────────────────────────────────────────────────────

#[test]
fn parse_mileage_form() {
    let f = ax::parse_allowance_form(&mileage_form()).unwrap();
    assert_eq!(f["found"], true);
    assert_eq!(f["title"], "Add Mileage");
    assert_eq!(f["action"], "/u/projects/111/mileages");
    assert_eq!(f["project_id"], json!(111));
    assert_eq!(f["route"], json!("mileages"));
    assert!(f["allowance_id"].is_null());
    assert_eq!(f["method"], json!("POST"));
    assert_eq!(f["model"], "payable_mileage");
    assert_eq!(f["submission_id"], 501);
    assert_eq!(f["date_min"], json!("2026-11-14"));
    assert_eq!(f["date_max"], json!("2026-11-20"));
    let by = by_key(&f);
    assert_eq!(by["mileage_count"]["required"], true);
    assert_eq!(by["mileage_count"]["label"], "Number of miles");
    assert!(by["mileage_rate"]["disabled"] == true && by["amount"]["disabled"] == true);
    assert_eq!(by["project_worker_location_id"]["value"], "10");
    assert_eq!(by["project_worker_location_id"]["options"].as_array().unwrap().len(), 2);
    assert_eq!(by["date"]["value"], "2026-11-20");
    assert_eq!(by["date"]["label"], "Date of expense");
    let a = &f["attachments"];
    assert!(a["required"] == true && a["label"] == "Mileage log" && a["multiple"] == true);
    assert!(a["template"].as_str().unwrap().ends_with("mileage.pdf"));
    assert_eq!(f["mileage_rates"]["sag_aftra"], 30.0);
    assert!(f["banner"].as_str().unwrap().contains("NOT taxable"));
    assert!(f["description"].as_str().unwrap().starts_with("A Mileage"));
}

#[test]
fn parse_per_diem_form() {
    let f = ax::parse_allowance_form(&per_diem_form()).unwrap();
    let by = by_key(&f);
    assert!(by["units"]["label"] == "Units" && by["units"]["required"] == true);
    assert_eq!(by["taxable"]["value"], "true");
    assert_eq!(by["per_diem_type"]["value"], "Meals & Incidentals");
    assert!(by["notes"]["required"] == false && f["attachments"]["required"] == false);
}

#[test]
fn parse_edit_form() {
    let f = ax::parse_allowance_form(EDIT_FORM).unwrap();
    assert_eq!(f["method"], json!("PATCH"));
    assert_eq!(f["allowance_id"], json!(77));
    assert_eq!(f["submission_id"], json!(502));
    assert_eq!(by_key(&f)["notes"]["value"], "Parking");
}

#[test]
fn parse_form_missing() {
    assert_eq!(ax::parse_allowance_form("<html><body>nope</body></html>").unwrap(), json!({"found": false}));
}

#[test]
fn parse_mileage_view() {
    let v = ax::parse_allowance_view(&mileage_view()).unwrap();
    assert!(v["type"] == "Mileage" && v["date"] == "Feb 25, 2026" && v["miles"] == 111.0);
    assert!(v["mileage_rate_per_mile"] == 0.67 && v["total"] == 74.37 && v["status"] == "Paid");
    assert_eq!(v["attachments"], json!([{"name": "log.pdf", "href": "/rails/active_storage/blobs/redirect/x/log.pdf"}]));
    assert!(v["payment"] == "#00000042" && v["paystub"] == "/u/worker/worker_payments/42/paystub");
    assert!(v["editable"] == false && v["delete_url"].is_null());
}

#[test]
fn parse_per_diem_view_split() {
    let v = ax::parse_allowance_view(&per_diem_view()).unwrap();
    assert!(v["amount"] == 60.0 && v["non_taxable"] == 40.0 && v["taxable_amount"] == 20.0);
    assert!(v["per_diem_type"] == "Meals & Incidentals" && v["notes"] == "Travel day");
    assert_eq!(v["fields"]["Daily amount"], "$60.00");
}

#[test]
fn parse_declined_view_edit_delete() {
    let v = ax::parse_allowance_view(&declined_view()).unwrap();
    assert!(v["status"] == "Declined" && v["reason"] == "Duplicate entry." && v["amount"] == 1025.0);
    assert!(v["edit_url"] == "/u/projects/111/expenses/77/edit" && v["delete_url"] == "/u/projects/111/expenses/77");
    assert_eq!(v["editable"], true);
}

#[test]
fn allowance_ref() {
    assert_eq!(
        ax::allowance_ref("/u/projects/1/expenses/5/edit").unwrap(),
        json!({"project_id": 1, "route": "expenses", "allowance_id": 5, "kind": "expense"})
    );
    assert_eq!(
        ax::allowance_ref("/u/projects/2/mileages/9").unwrap(),
        json!({"project_id": 2, "route": "mileages", "allowance_id": 9, "kind": "mileage"})
    );
    assert_eq!(
        ax::allowance_ref("/u/projects/3/work/4").unwrap(),
        json!({"project_id": 3, "route": "work", "allowance_id": 4, "kind": null})
    );
    assert!(ax::allowance_ref("").is_none());
}

/// Needs `core::importers::parse_crewcall_report` (ported separately).
#[test]
fn crewcall_mileage_report() {
    let days = crewcall_mileage(MILEAGE_CSV).unwrap();
    assert_eq!(days.len(), 1);
    let d = &days[0];
    assert_eq!(d["date"], json!("2026-11-16"));
    assert_eq!(d["label"], json!("Shoot Day 01"));
    assert_eq!(d["miles"], json!(13.1));
    assert_eq!(d["rate_per_mile"], json!(0.70));
    let froms: Vec<&str> = d["legs"].as_array().unwrap().iter().map(|l| l["from"].as_str().unwrap()).collect();
    assert_eq!(froms, ["Home", "Stage"]);
}

#[test]
fn mileage_log_is_trimmed() {
    let days = crewcall_mileage(MILEAGE_CSV).unwrap();
    let csv = mileage_log_csv(&days);
    assert_eq!(csv, "Date,Day,From,To,Miles\n2026-11-16,Shoot Day 01,Home,Stage,6.5\n2026-11-16,Shoot Day 01,Stage,Home,6.6\nTotal,,,,13.1\n");
    assert!(!csv.contains("0.70") && !csv.contains("4.55"));
}

#[test]
fn mileage_apply_is_gated() {
    let d = tmpdir("mileage-gate");
    let f = d.join("report.csv");
    std::fs::write(&f, MILEAGE_CSV).unwrap();
    let out = run(&d, &["import", "crewcall-mileage", f.to_str().unwrap(), "--apply"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not been verified"), "{}", String::from_utf8_lossy(&out.stderr));
}

// ── CLI (no browser) ─────────────────────────────────────────────────────

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(args)
        .env("WRAPBOOK_CLI_HOME", dir)
        .env("WRAPBOOK_CLI_SESSION", dir.join("session.json"))
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .env_remove("WRAPBOOK_ALLOW_UNVERIFIED")
        .output()
        .unwrap()
}

#[test]
fn cli_commands_registered() {
    let d = tmpdir("reg");
    let out = String::from_utf8_lossy(&run(&d, &["allowance", "--help"]).stdout).into_owned();
    for c in ["add", "list", "show", "form"] {
        assert!(out.contains(c), "{c} missing in:\n{out}");
    }
    assert!(String::from_utf8_lossy(&run(&d, &["import", "--help"]).stdout).contains("crewcall-mileage"));
}

#[test]
fn cli_add_apply_is_gated() {
    let d = tmpdir("gate");
    let rec = d.join("r.pdf");
    std::fs::write(&rec, b"x").unwrap();
    let out = run(
        &d,
        &["allowance", "add", "--kind", "expense", "--date", "2026-11-18", "--amount", "5", "--file",
          rec.to_str().unwrap(), "--apply", "--project", "1", "--timecard", "501"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not been verified"));
}

#[test]
fn cli_add_bad_input_is_clean_json_error() {
    let d = tmpdir("bad");
    let out = run(
        &d,
        &["--json", "allowance", "add", "--kind", "yacht", "--date", "2026-11-18", "--amount", "5", "--project",
          "1", "--timecard", "501"],
    );
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["error"], "AllowanceError");
    let out = run(
        &d,
        &["--json", "allowance", "add", "--kind", "meal", "--date", "2026-11-18", "--amount", "5", "--rate", "6",
          "--project", "1", "--timecard", "501"],
    );
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn cli_import_crewcall_mileage_preview() {
    let d = tmpdir("import");
    let p = d.join("Report.csv");
    std::fs::write(&p, MILEAGE_CSV).unwrap();
    let out = run(&d, &["--json", "import", "crewcall-mileage", p.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let data: Value = serde_json::from_slice(&out.stdout).unwrap();
    let e = data["entries"].as_array().unwrap();
    assert_eq!(e.len(), 1);
    assert_eq!(e[0]["date"], json!("2026-11-16"));
    assert_eq!(e[0]["miles"], json!(13.1));
    assert_eq!(data["checked"], json!([]));
    assert!(!e[0]["warnings"].as_array().unwrap().is_empty());
}
