//! Unit tests: synthetic fixtures shaped like Wrapbook/Crew Call markup. No browser, no network.
//! Port of tests/test_core.py.

#![allow(clippy::type_complexity)]

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use wrapbook_cli::core::{documents, importers, kit, parse, timecard as tc};
use wrapbook_cli::session::Session;

const PROJECTS_HTML: &str = r####"
<main>
<div class="card-next"><div class="card-next__header"><div class="flex flex--column gap-12">
  <div class="flex gap-8"><span>Declined timecard</span></div>
  <h2 class="text-header-20">Acme Films LLC</h2><h3 class="text-header-24">Test Spot</h3></div></div>
 <div class="card-next__body"><h4 class="text-body-14-semibold">1st AC</h4>
  <div><p class="text-body-12-semibold">Start/end dates</p><p class="text-body-12">Nov 1 - 20, 2026</p></div>
  <div><p class="text-body-12-semibold">Job &amp; pay</p><p class="text-body-12">Employee, 1st AC, Non-Union</p>
   <p class="text-body-12">Rate: $900/10-hour day</p><p class="text-body-12">Kit/box rentals: $200.00/day</p></div></div>
 <div class="card-next__footer"><a href="/u/projects/111/details">View project</a></div></div>
<div class="card-next"><div class="card-next__header"><div class="flex gap-8"></div>
  <h2>Other Co</h2><h3>Second</h3></div>
 <div class="card-next__body"><h4>2nd AC</h4>
  <div><p class="text-body-12-semibold">Start/end dates</p><p class="text-body-12">Oct 2, 2026</p></div>
  <div><p class="text-body-12-semibold">Job &amp; pay</p><p class="text-body-12">Employee, 2nd AC, Non-Union</p>
   <p class="text-body-12">Rate: $1,025/week</p></div></div>
 <div class="card-next__footer"><a href="/u/projects/222/details">View project</a></div></div>
<h2>Past Projects</h2>
<table><tr><th>Project</th><th>Company</th><th>Job Title</th><th></th></tr>
<tr><td>Old Job</td><td>Old Co</td><td>Data Wrangler</td><td><a href="/u/projects/99/details">View</a></td></tr></table>
</main>"####;
const DETAILS_HTML: &str = r####"
<table><tr><th>Week ending</th><th>Days Hours</th><th>Allowances</th><th>Gross</th><th></th><th>Timecard status</th><th>Payments</th><th>Created on</th><th></th></tr>
<tr><td><a href="/u/projects/111/submissions/501/edit">Nov 21, 2026</a></td><td>-</td><td>-</td><td>$0.00</td><td></td><td>Draft</td><td>-</td><td>Dec 01, 2026 10:07pm
   by Test</td><td><a href="/u/projects/111/submissions/501/edit">View</a></td></tr>
<tr><td><a href="/u/projects/111/submissions/500">Nov 14, 2026</a></td><td>2&nbsp;days 23.5&nbsp;hrs</td><td>1</td><td>$2,345.67</td><td></td><td>Paid</td><td>2</td><td>Nov 17, 2026</td><td><a href="/u/projects/111/submissions/500">View</a></td></tr>
</table>"####;
const TIMECARD_HTML: &str = r####"
<main><a href="/u/projects/111/submissions/500">Nov 14, 2026 Paid</a>
<p>W-9 form required for kit rentals</p>
<p>Deal summary</p><p>Employee, 1st AC,
   $900/10-hour day</p>
<div class="timecard-summary" id="versioned_breakdown_payable_shift_777">
 <h3 class="timecard-summary__title">Wed, Nov 11</h3>
 <p class="timecard-summary__gross-wages"><span class="timecard-summary__gross-wages-amt">$900.00</span></p>
 <table class="table-timecard-details">
  <tr><th>Start</th><td>10:30</td></tr>
  <tr><th>Meal 1</th><td>13:30 – 14:00</td></tr>
  <tr><th>Meal 2</th><td><span>-</span> – <span>-</span></td></tr>
  <tr><th>End</th><td>18:00</td></tr></table>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Time Worked</p><p class="timecard-summary__item-data">7 hrs</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Standard Wages</p><p class="timecard-summary__item-data">$600.00 • 8 hrs @ $75.0000/h</p></div>
</div>
<p>Gross wages</p><p>$2,237.00</p><p>Status</p><p>Paid</p><p>Payment</p><p>2</p>
<table><tr><th>Date</th><th>Type</th><th>Units</th><th>Status</th><th>Payment</th><th>Total amount</th><th></th></tr>
<tr><td>Nov 12</td><td>Kit/box fee</td><td>1</td><td>Paid</td><td>Completed</td><td>$777.00</td><td><a href="/u/projects/111/kit-rentals/888">View</a></td></tr></table>
</main>"####;
const PAYMENTS_HTML: &str = r####"
<table><tr><th>Status</th><th>Production Entity</th><th>Project</th><th>Items</th><th>Issued at</th><th>Net pay</th><th></th></tr>
<tr><td>Completed</td><td>Acme</td><td>Test Spot</td><td>2</td><td>Nov 23, 2026</td><td>$1,111.11</td>
<td><a href="/u/worker/worker_payments/42/paystub">View Paystub</a><a href="/u/worker/worker_payments/42/paystub.pdf">PDF</a></td></tr></table>
<a rel="next" href="/u/worker/payments?page=2">Next</a>"####;
const KIT_HTML: &str = r####"<div>View Kit/box fee<p>Date of expense</p><p>Daily amount</p><p>Oct 19, 2026</p><p>$1,250.00</p>
<p>Work location</p><p>San Francisco, CA, US</p><p>List kit items</p><p>• Monitor: $250/day</p><p>• Batteries: $150/day</p>
<p>Status</p><p>Paid</p><p>Payment</p><p>#00000042</p><p>Total amount</p><p>$1,250.00</p></div>"####;
const NEW_TC_HTML: &str = r####"<form action="/u/projects/111/submissions" method="post"><select name="start_date">
<option value="2026-11-15">Nov 21, 2026</option><option value="2026-11-08">Nov 14, 2026</option></select></form>"####;
const CREWCALL_CSV: &str = r####"JOB NAME,PROD. COMPANY,
Spot,Acme,

LABOR,EQUIPMENT,MILEAGE,TOTAL
2000.0,400.0,10.0,2410.0

SHOOT DAY 01,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/16/26,,0.5,8:00 AM,1:00 PM,1:30 PM,0.5,7:30 PM,7:30 PM,0.0,7:30 PM,0.0

CHARGEABLE MILEAGE,,RATE PER MILE:,0.76
START LOCATION,END LOCATION,MILES,INCOME
A,B,6.5,4.94
TOTAL:,,13.1,9.96

SHOOT DAY 02,,AM TRAVEL,CALL,1ST MEAL START,1ST MEAL END,1ST MEAL LENGTH,2ND MEAL START,2ND MEAL END,2ND MEAL LENGTH,WRAP,PM TRAVEL
11/17/26,,0.0,7:00 AM,12:00 PM,1:00 PM,1.0,6:00 PM,6:30 PM,0.5,9:00 PM,0.0
"####;
const WITHHOLDING_HTML: &str = r####"<table>
<tr><td>W-4</td><td><a href="/encrypted-attachments/abc/W-4.pdf?disposition=attachment">Download</a>
 <a href="/u/worker/forms/W4101/edit">Edit</a><a href="/u/worker/forms/W4101">View</a></td></tr>
<tr><td>W-9 Form</td><td><a href="/u/worker/W-9-form/download.pdf">Download</a><a href="/u/worker/W-9-form/edit">Edit</a></td></tr>
<tr><td>Federal</td><td><a href="/u/worker/flows/FEDERAL/edit">Edit</a></td></tr></table>"####;
const YEAR_END_HTML: &str = r####"<table>
<tr><td>2025 Form W-2
      (Worker Copy)</td><td><a href="/u/worker/tax-documents/11">View</a></td></tr>
<tr><td>2024 California 2nd EITC notice (Worker Copy)</td><td><a href="/u/worker/tax-documents/12">View</a></td></tr>
</table>"####;
const DOCS_HTML: &str = r####"<table><tr><th>Document name</th><th>Description</th><th>Created on</th><th></th></tr></table>
<table><tr><th>Document</th><th>Description</th><th></th></tr>
<tr><td>I-9 Form</td><td>Waiting for company representative to sign form.</td><td><a href="/u/projects/5/I-9">View I-9 form</a></td></tr></table>
<table><tr><th>Startwork</th><th>Your signature</th><th>Company signature</th><th></th></tr>
<tr><td>Deal Memo</td><td>Viewed: Nov 12, 2026 1:49PM</td><td>No signature required</td><td><a href="/u/projects/5/startwork/71.pdf">Download</a></td></tr>
<tr><td>NDA</td><td>Not signed</td><td>No signature required</td><td><a href="/u/projects/5/startwork/72.pdf">Download</a></td></tr></table>"####;
const PROFILE_HTML: &str = r####"<main><p>SSN:</p><p>***-**-1234</p>
<table><tr><th>Loan-Out Info</th><th>Payment Method</th><th>End of Year Tax Forms</th></tr>
<tr><td>Direct deposit: Checking</td><td><a href="#">Edit</a></td></tr>
<tr><td>Delivered digitally</td><td><a href="#">Edit</a></td></tr></table>
<div>Loan-Out Info</div><div>Loan out information to be completed.</div></main>"####;

fn form_html() -> String {
    let mut s = String::from(
        r####"<form id="form_payables_submission_501" action="/u/projects/111/submissions/501" method="post">
<input type="hidden" name="_method" value="patch"><input type="hidden" name="authenticity_token" value="x">
"####,
    );
    for i in 0..7 {
        s += &format!(
            r####"
<input type="hidden" name="payables_submission[shifts_attributes][{i}][date]" value="2026-11-{d}">
<input type="hidden" name="payables_submission[shifts_attributes][{i}][_dirty]" value="0">
<select name="payables_submission[shifts_attributes][{i}][project_worker_location_id]"><option value="55">San Francisco, CA, US</option></select>
<input type="hidden" name="payables_submission[shifts_attributes][{i}][rate_id]" value="66">
<input type="text" name="payables_submission[shifts_attributes][{i}][detail_attributes][localized_start_at]" value="">
"####,
            d = 15 + i
        );
    }
    s += r####"
<select name="payables_submission[value]"><option value="">Search</option>
<option value="/u/projects/111/kit-rentals/new?date=2026-11-20&amp;payables_submission_id=501&amp;start_date=2026-11-15">Kit/box fee</option>
<option value="/u/projects/111/meal-per-diems/new?date=2026-11-20&amp;start_date=2026-11-15&amp;taxable=false">Per diem</option>
</select><button type="submit">Save</button></form>"####;
    s
}

fn meals(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn tmpdir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("wbcli-core-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

// ── timecard.py ──────────────────────────────────────────────────────────

#[test]
fn parse_time_formats() {
    for (raw, minutes) in [
        ("07:00", 420), ("7:00", 420), ("19:30", 1170), ("7am", 420), ("7:30 pm", 1170), ("7:30PM", 1170),
        ("0730", 450), ("7.5", 450), ("19.25", 1155), ("12pm", 720), ("12am", 0), ("12:15 a.m.", 15), ("23:59", 1439), ("8", 480),
    ] {
        assert_eq!(tc::parse_time(raw).unwrap(), minutes, "{raw}");
    }
}

#[test]
fn parse_time_rejects() {
    for bad in ["25:00", "7:75", "13pm", "noon", "", "7:3"] {
        assert_eq!(tc::parse_time(bad).unwrap_err().kind, "TimeError", "{bad}");
    }
}

#[test]
fn to_wrapbook() {
    for (minutes, out) in [(0, "12:00AM"), (420, "7:00AM"), (720, "12:00PM"), (1170, "7:30PM"), (1439, "11:59PM"), (1440 + 60, "1:00AM")] {
        assert_eq!(tc::to_wrapbook(minutes), out);
    }
}

#[test]
fn parse_range() {
    assert_eq!(tc::parse_range("13:00-13:30").unwrap(), (780, 810));
    assert_eq!(tc::parse_range("1pm to 1:30pm").unwrap(), (780, 810));
    assert_eq!(tc::parse_range("13:00").unwrap_err().kind, "TimeError");
}

#[test]
fn build_day_fields_and_hours() {
    let d = tc::build_day("2026-11-20", Some("7am"), Some("7:30pm"), &meals(&["1pm-1:30pm"]), false).unwrap();
    assert_eq!(d["fields"]["localized_start_at"], "7:00AM");
    assert_eq!(d["fields"]["localized_end_at"], "7:30PM");
    assert_eq!(d["fields"]["localized_meal_1_start_at"], "1:00PM");
    assert_eq!(d["fields"]["localized_meal_2_start_at"], "");
    assert_eq!(d["summary"]["hours_on_clock"], json!(12.0));
    assert_eq!(d["warnings"], json!([]));
}

#[test]
fn build_day_two_meals() {
    let d = tc::build_day("2026-11-20", Some("06:00"), Some("22:00"), &meals(&["12:00-12:30", "18:00-18:30"]), false).unwrap();
    assert_eq!(d["fields"]["localized_meal_2_end_at"], "6:30PM");
    assert_eq!(d["summary"]["hours_on_clock"], json!(15.0));
}

#[test]
fn build_day_overnight_warns() {
    let d = tc::build_day("2026-11-20", Some("18:00"), Some("02:00"), &meals(&["22:00-22:30"]), false).unwrap();
    assert_eq!(d["summary"]["hours_on_clock"], json!(7.5));
    assert!(d["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("midnight")));
}

#[test]
fn build_day_rejects() {
    let cases: Vec<(&str, Option<&str>, Option<&str>, Vec<String>)> = vec![
        ("2026-13-01", Some("7"), Some("19"), vec![]),
        ("2026-11-20", Some("7"), None, vec![]),
        ("2026-11-20", Some("07:00"), Some("07:00"), vec![]),
        ("2026-11-20", Some("08:00"), Some("18:00"), meals(&["07:00-07:30"])),
        ("2026-11-20", Some("08:00"), Some("18:00"), meals(&["12:00-13:00", "12:30-13:30"])),
        ("2026-11-20", Some("08:00"), Some("18:00"), meals(&["10:00-10:30", "12:00-12:30", "14:00-14:30"])),
    ];
    for (date, s, e, m) in cases {
        assert_eq!(tc::build_day(date, s, e, &m, false).unwrap_err().kind, "TimeError", "{date} {s:?} {e:?} {m:?}");
    }
}

#[test]
fn clear_and_copy_day() {
    let c = tc::build_day("2026-11-20", None, None, &[], true).unwrap();
    assert!(c["fields"].as_object().unwrap().values().all(|v| v == ""));
    assert_eq!(c["summary"], json!({"cleared": true}));
    let src = tc::build_day("2026-11-19", Some("8"), Some("18"), &[], false).unwrap();
    let d = tc::copy_day(&src, "2026-11-20").unwrap();
    assert_eq!(d["date"], "2026-11-20");
    assert_eq!(d["fields"]["localized_end_at"], "6:00PM");
}

// ── allowances.py (kit) ──────────────────────────────────────────────────

#[test]
fn build_kit_totals() {
    let d = tmpdir("kit1");
    let f = d.join("items.txt");
    std::fs::write(&f, "Monitor\nBatteries\n").unwrap();
    let k = kit::build_kit("2026-11-20", 250.0, 2.0, None, f.to_str(), &[]).unwrap();
    assert_eq!(k["total"], json!(500.0));
    assert_eq!(k["unit_amount"], json!(250.0));
    assert_eq!(k["notes"], "Monitor\nBatteries");
}

#[test]
fn build_kit_rejects() {
    let missing = vec!["/nonexistent/inv.csv".to_string()];
    let cases: Vec<(&str, f64, f64, Option<&str>, Vec<String>)> = vec![
        ("2026-11-20", 0.0, 1.0, Some("x"), vec![]),
        ("2026-11-20", -5.0, 1.0, Some("x"), vec![]),
        ("2026-11-20", 100.0, 0.0, Some("x"), vec![]),
        ("nope", 100.0, 1.0, Some("x"), vec![]),
        ("2026-11-20", 100.0, 1.0, None, vec![]),
        ("2026-11-20", 100.0, 1.0, None, missing),
    ];
    for (date, daily, units, items, files) in cases {
        assert_eq!(kit::build_kit(date, daily, units, items, None, &files).unwrap_err().kind, "KitError");
    }
}

#[test]
fn build_kit_file_only() {
    let d = tmpdir("kit2");
    let f = d.join("inv.csv");
    std::fs::write(&f, "item,rate\n").unwrap();
    let fs = f.to_str().unwrap().to_string();
    let k = kit::build_kit("2026-11-20", 100.0, 1.0, None, None, std::slice::from_ref(&fs)).unwrap();
    assert_eq!(k["files"], json!([fs]));
    assert_eq!(k["notes"], "");
}

#[test]
fn kit_list_from_lines() {
    let txt = kit::kit_list_from_lines(&[("Monitor".into(), 250.0, 1.0), ("Receiver".into(), 100.0, 2.0)], 2.0);
    assert!(txt.contains("• Receiver: $100/day × 2 = $200"));
    assert!(txt.contains("Gear subtotal: $450/day") && txt.contains("2 days: $900"));
}

// ── parse.py ─────────────────────────────────────────────────────────────

#[test]
fn money() {
    for (s, v) in [("$1,250.00", Some(1250.0)), ("$0.00", Some(0.0)), ("-", None), ("", None), ("($5.00)", Some(-5.0)),
                   ("-$3.50", Some(-3.5)), ("$600.00 • 8 hrs", Some(600.0))] {
        assert_eq!(parse::money(Some(s)), v, "{s}");
    }
}

#[test]
fn parse_projects() {
    let d = parse::parse_projects(PROJECTS_HTML);
    let cur = d["current"].as_array().unwrap();
    let (a, b) = (&cur[0], &cur[1]);
    assert_eq!(a["id"], 111);
    assert_eq!(a["company"], "Acme Films LLC");
    assert_eq!(a["name"], "Test Spot");
    assert_eq!(a["rate"], "$900/10-hour day");
    assert_eq!(a["kit_rate"], "$200.00/day");
    assert_eq!(a["deal"], "Employee, 1st AC, Non-Union");
    assert_eq!(a["flags"], json!(["Declined timecard"]));
    assert_eq!(b["id"], 222);
    assert!(b["kit_rate"].is_null());
    assert_eq!(b["flags"], json!([]));
    assert_eq!(d["past"], json!([{"id": 99, "name": "Old Job", "company": "Old Co", "job_title": "Data Wrangler"}]));
}

#[test]
fn parse_project_details() {
    let d = parse::parse_project_details(DETAILS_HTML);
    let subs = d["submissions"].as_array().unwrap();
    let (draft, paid) = (&subs[0], &subs[1]);
    assert_eq!(draft["id"], 501);
    assert_eq!(draft["editable"], true);
    assert_eq!(draft["status"], "Draft");
    assert_eq!(draft["gross"], json!(0.0));
    assert_eq!(draft["created"], "Dec 01, 2026 10:07pm by Test");
    assert_eq!(paid["id"], 500);
    assert_eq!(paid["editable"], false);
    assert_eq!(paid["days"], json!(2.0));
    assert_eq!(paid["hours"], json!(23.5));
    assert_eq!(paid["gross"], json!(2345.67));
    assert_eq!(paid["allowances"], "1");
}

#[test]
fn parse_timecard() {
    let t = parse::parse_timecard(TIMECARD_HTML);
    assert_eq!(t["week_ending"], "Nov 14, 2026");
    assert_eq!(t["status"], "Paid");
    assert_eq!(t["gross"], json!(2237.0));
    assert_eq!(t["deal"], "Employee, 1st AC, $900/10-hour day");
    let day = &t["days"][0];
    assert_eq!(day["shift_id"], 777);
    assert_eq!(day["gross"], json!(900.0));
    assert_eq!(day["times"]["Meal 1"], json!(["13:30", "14:00"]));
    assert!(day["times"]["Meal 2"].is_null());
    assert_eq!(day["times"]["Start"], "10:30");
    assert_eq!(day["items"]["Time Worked"], "7 hrs");
    assert_eq!(t["allowances"][0]["total"], json!(777.0));
    assert!(t["allowances"][0]["href"].as_str().unwrap().ends_with("/kit-rentals/888"));
    assert_eq!(t["notices"], json!(["W-9 form required for kit rentals"]));
}

#[test]
fn parse_timecard_draft_day_gross_is_null_without_dollar() {
    let html = r####"<main><a href="/u/projects/111/submissions/502">Nov 21, 2026 Draft</a>
<div class="timecard-summary" id="versioned_breakdown_payable_shift_901">
 <h3 class="timecard-summary__title">Mon, Nov 16</h3>
 <p class="timecard-summary__gross-wages"><span class="timecard-summary__gross-wages-amt">10</span></p>
</div>
<div class="timecard-summary" id="versioned_breakdown_payable_shift_902">
 <h3 class="timecard-summary__title">Tue, Nov 17</h3>
 <p class="timecard-summary__gross-wages"><span class="timecard-summary__gross-wages-amt">$250.00</span></p>
</div></main>"####;
    let t = parse::parse_timecard(html);
    assert!(t["days"][0]["gross"].is_null());
    assert_eq!(t["days"][1]["gross"], json!(250.0));
}

#[test]
fn parse_timecard_form() {
    let f = parse::parse_timecard_form(&form_html());
    assert_eq!(f["editable"], true);
    assert_eq!(f["week_start"], "2026-11-15");
    assert_eq!(f["action"], "/u/projects/111/submissions/501");
    let dates: Vec<String> = f["shifts"].as_array().unwrap().iter().map(|s| s["date"].as_str().unwrap().to_string()).collect();
    assert_eq!(dates, (15..22).map(|d| format!("2026-11-{d}")).collect::<Vec<_>>());
    assert_eq!(f["shifts"][0]["project_worker_location_id"], "55");
    assert!(f["shifts"][0].get("localized_start_at").is_some());
    let types = f["allowance_types"].as_array().unwrap();
    let kinds: Vec<&str> = types.iter().map(|t| t["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["kit-rentals", "meal-per-diems"]);
    assert_eq!(types[1]["taxable"], "false");
}

#[test]
fn parse_timecard_form_not_draft() {
    assert_eq!(parse::parse_timecard_form("<main>read only</main>"),
               json!({"editable": false, "shifts": [], "allowance_types": []}));
}

#[test]
fn parse_new_timecard_options() {
    assert_eq!(
        parse::parse_new_timecard_options(NEW_TC_HTML),
        json!([{"start_date": "2026-11-15", "week_ending": "Nov 21, 2026"},
               {"start_date": "2026-11-08", "week_ending": "Nov 14, 2026"}])
    );
}

#[test]
fn parse_kit_rental() {
    let k = parse::parse_kit_rental(KIT_HTML);
    assert_eq!(k["date"], "Oct 19, 2026");
    assert_eq!(k["daily_amount"], json!(1250.0));
    assert_eq!(k["total"], json!(1250.0));
    assert_eq!(k["items"], "• Monitor: $250/day\n• Batteries: $150/day");
    assert_eq!(k["payment"], "#00000042");
}

#[test]
fn parse_payments_and_next() {
    let p = parse::parse_payments(PAYMENTS_HTML);
    assert_eq!(p, json!([{"id": 42, "status": "Completed", "entity": "Acme", "project": "Test Spot", "items": "2",
        "issued": "Nov 23, 2026", "net_pay": 1111.11, "paystub": "/u/worker/worker_payments/42/paystub",
        "paystub_pdf": "/u/worker/worker_payments/42/paystub.pdf"}]));
    assert_eq!(parse::next_page_link(PAYMENTS_HTML).as_deref(), Some("/u/worker/payments?page=2"));
    assert_eq!(parse::next_page_link("<a href='#'>x</a>"), None);
}

// ── importers.py ─────────────────────────────────────────────────────────

#[test]
fn parse_crewcall_report() {
    let r = importers::parse_crewcall_report(CREWCALL_CSV).unwrap();
    assert_eq!(r["job"], json!({"name": "Spot", "company": "Acme"}));
    assert_eq!(r["totals"]["equipment"], json!(400.0));
    let (d1, d2) = (&r["days"][0], &r["days"][1]);
    assert_eq!(d1["date"], "2026-11-16");
    assert_eq!(d1["meals"], json!(["1:00 PM-1:30 PM"]));
    assert_eq!(d1["mileage_miles"], json!(13.1));
    assert_eq!(d1["am_travel_h"], json!(0.5));
    assert_eq!(d2["meals"], json!(["12:00 PM-1:00 PM", "6:00 PM-6:30 PM"]));
    assert_eq!(d2["end"], "9:00 PM");
}

#[test]
fn crewcall_to_days() {
    let (days, notes) = importers::crewcall_to_days(&importers::parse_crewcall_report(CREWCALL_CSV).unwrap()).unwrap();
    assert_eq!(days[0]["fields"]["localized_start_at"], "8:00AM");
    assert_eq!(days[0]["source"], "Shoot Day 01");
    assert_eq!(days[1]["fields"]["localized_meal_2_end_at"], "6:30PM");
    assert_eq!(days[1]["summary"]["hours_on_clock"], json!(12.5));
    let joined = notes.join("\n");
    assert!(joined.contains("13.1 chargeable miles") && joined.contains("$400.00 equipment") && joined.contains("travel"));
}

#[test]
fn crewcall_bad_date() {
    let e = importers::parse_crewcall_report(&CREWCALL_CSV.replace("11/16/26", "16th Nov")).unwrap_err();
    assert_eq!(e.kind, "ValueError");
}

#[test]
fn crewcall_fixture_file() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/crewcall_report.csv");
    let r = importers::parse_crewcall_report(&std::fs::read_to_string(p).unwrap()).unwrap();
    assert_eq!(r["days"].as_array().unwrap().len(), 3);
}

// ── session.rs ───────────────────────────────────────────────────────────

fn day(date: &str) -> Value {
    tc::build_day(date, Some("7"), Some("19"), &[], false).unwrap()
}

#[test]
fn session_roundtrip_and_mode() {
    let d = tmpdir("sess1");
    let p = d.join("s.json");
    let mut s = Session::load(Some(p.clone()));
    s.use_project(111, Some("Test Spot"));
    s.use_timecard(501, Some("Nov 21, 2026"), Some("2026-11-15"));
    s.stage(day("2026-11-20"));
    s.save().unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    let s2 = Session::load(Some(p));
    assert_eq!(s2.get_i64("submission_id"), Some(501));
    assert_eq!(s2.staged().iter().map(|d| d["date"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["2026-11-20"]);
}

#[test]
fn session_switch_clears_staged() {
    let d = tmpdir("sess2");
    let mut s = Session::load(Some(d.join("s.json")));
    s.use_project(111, None);
    s.use_timecard(501, None, None);
    s.stage(day("2026-11-20"));
    s.use_timecard(502, None, None);
    assert!(s.staged().is_empty());
    s.use_timecard(502, None, None);
    s.stage(day("2026-11-20"));
    s.use_project(222, None);
    assert!(s.staged().is_empty() && s.get("submission_id").is_null());
}

#[test]
fn session_unstage_and_order() {
    let d = tmpdir("sess3");
    let mut s = Session::load(Some(d.join("s.json")));
    for x in ["2026-11-21", "2026-11-19", "2026-11-20"] {
        s.stage(day(x));
    }
    let dates = |s: &Session| s.staged().iter().map(|d| d["date"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(dates(&s), ["2026-11-19", "2026-11-20", "2026-11-21"]);
    s.unstage(Some("2026-11-20"));
    assert_eq!(s.staged().len(), 2);
    s.unstage(None);
    assert!(s.staged().is_empty());
}

// ── CLI (no browser needed) ──────────────────────────────────────────────

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(dir: &Path, args: &[&str]) -> Out {
    let o = Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(args)
        .env("WRAPBOOK_CLI_SESSION", dir.join("session.json"))
        .env("WRAPBOOK_CLI_HOME", dir)
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .env_remove("WRAPBOOK_ALLOW_UNVERIFIED")
        .output()
        .unwrap();
    Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

#[test]
fn cli_stage_flow() {
    let d = tmpdir("cli1");
    assert_eq!(run(&d, &["timecard", "set-day", "2026-11-20", "--start", "7am", "--end", "7pm", "--meal", "1pm-1:30pm"]).code, 0);
    assert_eq!(run(&d, &["timecard", "copy-day", "2026-11-20", "2026-11-21"]).code, 0);
    let out = run(&d, &["--json", "timecard", "staged"]);
    let data: Value = serde_json::from_str(&out.stdout).unwrap();
    let dates: Vec<&str> = data["staged"].as_array().unwrap().iter().map(|d| d["date"].as_str().unwrap()).collect();
    assert_eq!(dates, ["2026-11-20", "2026-11-21"]);
}

#[test]
fn cli_set_day_output() {
    let d = tmpdir("cli1b");
    let out = run(&d, &["timecard", "set-day", "2026-11-20", "--start", "7am", "--end", "7pm", "--meal", "1pm-1:30pm"]);
    assert_eq!(out.stdout.trim(), "Staged 2026-11-20: 07:00-19:00 meals 1pm-1:30pm (11.5 h on the clock)");
}

#[test]
fn cli_bad_time_is_clean_error() {
    let d = tmpdir("cli2");
    let out = run(&d, &["--json", "timecard", "set-day", "2026-11-20", "--start", "7am", "--end", "noonish"]);
    assert_eq!(out.code, 1);
    assert_eq!(serde_json::from_str::<Value>(&out.stdout).unwrap()["error"], "TimeError");
}

#[test]
fn cli_global_dry_run_does_not_persist() {
    let d = tmpdir("cli3");
    run(&d, &["--dry-run", "timecard", "set-day", "2026-11-20", "--start", "7", "--end", "19"]);
    assert!(!d.join("session.json").exists());
}

#[test]
fn cli_write_gate() {
    let d = tmpdir("cli4");
    run(&d, &["timecard", "set-day", "2026-11-20", "--start", "7", "--end", "19"]);
    let out = run(&d, &["timecard", "save", "--apply", "--project", "1", "501"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("not been verified"), "{}", out.stderr);
    let out = run(&d, &["kit", "add", "--date", "2026-11-20", "--daily", "100", "--items", "x", "--apply", "--project", "1", "--timecard", "501"]);
    assert_eq!(out.code, 2);
}

#[test]
fn cli_config_set() {
    let d = tmpdir("cli5");
    assert_eq!(run(&d, &["config", "set", "writes_verified", "true"]).code, 0);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(d.join("session.json")).unwrap()).unwrap();
    assert_eq!(v["config"]["writes_verified"], true);
}

#[test]
fn cli_import_crewcall() {
    let d = tmpdir("cli6");
    let f = d.join("report.csv");
    std::fs::write(&f, CREWCALL_CSV).unwrap();
    let out = run(&d, &["--json", "import", "crewcall", f.to_str().unwrap(), "--stage"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let data: Value = serde_json::from_str(&out.stdout).unwrap();
    let dates: Vec<&str> = data["days"].as_array().unwrap().iter().map(|d| d["date"].as_str().unwrap()).collect();
    assert_eq!(dates, ["2026-11-16", "2026-11-17"]);
    assert_eq!(data["staged"], true);
    let s: Value = serde_json::from_str(&std::fs::read_to_string(d.join("session.json")).unwrap()).unwrap();
    assert_eq!(s["staged"].as_object().unwrap().len(), 2);
}

#[test]
fn cli_requires_project() {
    let d = tmpdir("cli7");
    let out = run(&d, &["timecard", "show"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("project use"), "{}", out.stderr);
}

#[test]
fn cli_submit_needs_its_own_flag() {
    let d = tmpdir("cli8");
    assert_eq!(run(&d, &["config", "set", "writes_verified", "true"]).code, 0);
    let out = run(&d, &["timecard", "submit", "--confirm", "--project", "1", "501"]);
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("submit_verified"), "{}", out.stderr);
}

// ── tax documents / onboarding parsers ───────────────────────────────────

#[test]
fn parse_withholding_forms() {
    let w = parse::parse_withholding_forms(WITHHOLDING_HTML);
    let forms: Vec<&str> = w.as_array().unwrap().iter().map(|x| x["form"].as_str().unwrap()).collect();
    assert_eq!(forms, ["W-4", "W-9 Form"]);
    assert!(w[0]["download"].as_str().unwrap().starts_with("/encrypted-attachments/"));
    assert!(w[0]["edit"].as_str().unwrap().ends_with("/edit"));
    assert_eq!(w[1]["download"], "/u/worker/W-9-form/download.pdf");
}

#[test]
fn parse_year_end_forms() {
    let y = parse::parse_year_end_forms(YEAR_END_HTML);
    assert_eq!(y[0], json!({"id": 11, "year": 2025, "form": "Form W-2", "copy": "Worker Copy", "href": "/u/worker/tax-documents/11"}));
    assert_eq!(y[1]["year"], 2024);
    assert_eq!(y[1]["form"], "California 2nd EITC notice");
}

#[test]
fn parse_project_documents() {
    let d = parse::parse_project_documents(DOCS_HTML);
    assert!(d["i9"]["status"].as_str().unwrap().starts_with("Waiting for company"));
    let ids: Vec<i64> = d["startwork"].as_array().unwrap().iter().map(|s| s["id"].as_i64().unwrap()).collect();
    assert_eq!(ids, [71, 72]);
    assert_eq!(d["shared"], json!([]));
    let signed: Vec<bool> = d["startwork"].as_array().unwrap().iter().map(|s| documents::signed(s["your_signature"].as_str())).collect();
    assert_eq!(signed, [true, false]);
}

#[test]
fn parse_onboarding_flags() {
    let html = PROJECTS_HTML.replace(
        r#"<h4 class="text-body-14-semibold">1st AC</h4>"#,
        r#"<svg data-tippy-content="Onboarding incomplete"></svg><h4>1st AC</h4>"#,
    );
    assert_eq!(parse::parse_onboarding_flags(&html), json!({"111": "Onboarding incomplete", "222": null}));
}

#[test]
fn parse_worker_profile() {
    let p = parse::parse_worker_profile(PROFILE_HTML);
    assert_eq!(p["ssn_on_file"], true);
    assert_eq!(p["items"]["Payment Method"], "Direct deposit: Checking");
    assert_eq!(p["items"]["End of Year Tax Forms"], "Delivered digitally");
    assert_eq!(p["items"]["Loan-Out Info"], "Loan out information to be completed.");
}

// ── per-day rate ─────────────────────────────────────────────────────────

fn rate_options() -> Vec<(String, String)> {
    vec![
        ("11".into(), "Test Spot - Non-Union - 2nd AC (Shoot) - $925/10-hour day".into()),
        ("22".into(), "Test Spot - Non-Union - 1st AC (Prep) - $950/10-hour day".into()),
        ("33".into(), "Test Spot - Non-Union - 1st AC (Shoot) - $1,000/10-hour day".into()),
    ]
}

#[test]
fn match_rate_unique_ambiguous_none() {
    let o = rate_options();
    assert_eq!(tc::match_rate(&o, "prep").unwrap().0, "22");
    assert_eq!(tc::match_rate(&o, "  PREP ").unwrap().0, "22");
    assert_eq!(tc::match_rate(&o, "2nd ac").unwrap().0, "11");
    assert_eq!(tc::match_rate(&o, "$1,000").unwrap().0, "33");
    // exact id wins even though "22" is also a substring of nothing else, and "11" is not a label substring
    assert_eq!(tc::match_rate(&o, "33").unwrap().0, "33");
    // several labels contain "shoot"
    let e = tc::match_rate(&o, "shoot").unwrap_err().to_string();
    assert!(e.contains("ambiguous") && e.contains("22 = "), "{e}");
    let e = tc::match_rate(&o, "grip").unwrap_err().to_string();
    assert!(e.contains("No rate matches") && e.contains("11 = "), "{e}");
    assert!(tc::match_rate(&o, "").is_err());
    // single-rate deal: matches its id or label only
    let one = vec![("7".to_string(), "Solo - $900/day".to_string())];
    assert_eq!(tc::match_rate(&one, "7").unwrap().0, "7");
    assert!(tc::match_rate(&one, "prep").is_err());
}

#[test]
fn rate_staging_copy_and_summary() {
    let mut day = tc::build_day("2026-11-20", Some("7am"), Some("7pm"), &[], false).unwrap();
    tc::set_rate(&mut day, " prep ").unwrap();
    assert_eq!(day["rate"], "prep");
    assert_eq!(day["summary"]["rate"], "prep");
    assert!(tc::set_rate(&mut day, "  ").is_err());
    let copy = tc::copy_day(&day, "2026-11-21").unwrap();
    assert_eq!(copy["rate"], "prep");
    assert_eq!(copy["summary"]["rate"], "prep");
    let plain = tc::build_day("2026-11-20", Some("7am"), Some("7pm"), &[], false).unwrap();
    assert!(tc::copy_day(&plain, "2026-11-21").unwrap().get("rate").is_none());
}

#[test]
fn cli_rate_stage_copy_staged() {
    let d = tmpdir("cli-rate");
    let out = run(&d, &["timecard", "set-day", "2026-11-20", "--start", "7am", "--end", "7pm", "--rate", "prep"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "Staged 2026-11-20: 07:00-19:00 rate 'prep' (12.0 h on the clock)");
    assert_eq!(run(&d, &["timecard", "copy-day", "2026-11-20", "2026-11-21"]).code, 0);
    run(&d, &["timecard", "set-day", "2026-11-22", "--start", "8am", "--end", "6pm"]);
    let out = run(&d, &["--json", "timecard", "staged"]);
    let data: Value = serde_json::from_str(&out.stdout).unwrap();
    let st = data["staged"].as_array().unwrap();
    assert_eq!(st[0]["rate"], "prep");
    assert_eq!(st[1]["rate"], "prep");
    assert_eq!(st[1]["summary"]["rate"], "prep");
    assert!(st[2].get("rate").is_none());
    let out = run(&d, &["timecard", "set-day", "2026-11-23", "--start", "8am", "--end", "6pm", "--rate", " "]);
    assert_eq!(out.code, 1);
}

const XERO_CSV: &str = "*ContactName,EmailAddress,*InvoiceNumber,Reference,*InvoiceDate,*DueDate,InventoryItemCode,*Description,*Quantity,*UnitAmount,*AccountCode,*TaxType
Acme Pictures,,INV-100,Spot Job,11/20/2026,12/20/2026,2nd AC (Normal 1.0x),\"Pre Day 01
10:30 AM - 5:30 PM (-30m Lunch)
*Minimum 10 Hour Day*\",1,500,200,None
Acme Pictures,,INV-100,Spot Job,11/20/2026,12/20/2026,2nd AC (Normal 1.0x),\"Shoot Day 01
8:00 AM - 3:30 PM (-60m Lunch)\",1,600,200,None
Acme Pictures,,INV-100,Spot Job,11/20/2026,12/20/2026,2nd AC (Overtime 1.5x),\"Shoot Day 01 
3:30 PM - 6:30 PM\",3,90,200,None
Acme Pictures,,INV-100,Spot Job,11/20/2026,12/20/2026,Camera Assistant Kit,Dates: 11/16/26,1,50,200,None
Acme Pictures,,INV-100,Spot Job,11/20/2026,12/20/2026,Mileage ($0.70/mi),\"Dates: 11/16/26
Shoot Day 01: 6.5mi + 6.6mi = 13.1mi\",13.1,0.7,200,None
";

#[test]
fn parse_crewcall_xero_invoice() {
    let r = importers::parse_crewcall_xero(XERO_CSV).unwrap();
    assert_eq!(r["invoice"]["number"], "INV-100");
    let days = r["days"].as_array().unwrap();
    assert_eq!(days.len(), 2);
    assert_eq!(days[0]["label"], "Pre Day 01");
    assert_eq!(days[0]["call"], "10:30 AM");
    assert_eq!(days[0]["wrap"], "5:30 PM");
    assert_eq!(days[0]["lunch_minutes"], 30);
    assert_eq!(days[0]["minimum_day"], "Minimum 10 Hour Day");
    assert!(days[0]["date"].is_null());
    assert_eq!(days[1]["call"], "8:00 AM");
    assert_eq!(days[1]["normal_wrap"], "3:30 PM");
    assert_eq!(days[1]["wrap"], "6:30 PM");
    assert_eq!(days[1]["overtime"][0]["multiplier"], "1.5");
    assert_eq!(r["kit"][0]["dates"], json!(["2026-11-16"]));
    assert_eq!(r["kit"][0]["unit_amount"], json!(50.0));
    let mi = &r["mileage"][0];
    assert_eq!(mi["label"], "Shoot Day 01");
    assert_eq!(mi["miles"], json!(13.1));
    assert_eq!(mi["legs_miles"], json!([6.5, 6.6]));
    assert_eq!(mi["rate_per_mile"], json!(0.7));
    assert!(r["notes"].as_array().unwrap().is_empty());
    assert!(!r.to_string().contains("600"));
}
