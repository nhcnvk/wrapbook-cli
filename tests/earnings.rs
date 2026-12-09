//! Earnings: offline tests on synthetic paystub/timecard markup (port of tests/test_earnings.py;
//! the live E2E tests need the dedicated, logged-in Chrome and are not ported).
//! Every name, address and amount below is made up.

use serde_json::{Value, json};
use std::process::Command;
use wrapbook_cli::core::earnings as earn;

const CARDS: &str = r#"
<div class="layout-cards-paystub">
 <div class="card-paystub"><h2 class="card-paystub__title">Worker</h2>
  <address class="card-paystub__address card-paystub__address--primary">Doe, Jane<br>1 Test St<br>Nowhere, CA, 90000-0000</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Controlling employer</h2>
  <address class="card-paystub__address">Acme Films LLC<br>2 Studio Way<br>Burbank, CA, 91500-0000</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Payroll employer</h2>
  <address class="card-paystub__address">TakeOne Network Corp. DBA Wrapbook<br>3 Park Ave<br>New York, NY, 10000-0000<br>FEIN#: 00-0000000</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Project</h2><address class="card-paystub__address">Test Spot</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Worker classification</h2><address class="card-paystub__address">Employee</address></div>
 <div class="card-paystub"><h2 class="card-paystub__title">Job title</h2><address class="card-paystub__address">1st AC</address></div>
</div>"#;

fn two_col(title: &str, rows: &[(&str, &str)]) -> String {
    let body: String = rows
        .iter()
        .map(|(a, b)| format!(r#"<tr class="table__tr"><td class="table__td">{a}</td><td class="table__td">{b}</td></tr>"#))
        .collect();
    format!(
        r#"<h2 class="text-header-24">{title}</h2><table class="table table--two-col"><thead class="table__thead"><tr class="table__tr"><th class="table__th">Item</th><th class="table__th">Amount</th></tr></thead><tbody>{body}</tbody></table>"#
    )
}

fn stub(net: &str, date: &str, earnings_tbl: &str, deductions_tbl: &str, summary: &[(&str, &str)], linked: &[(&str, &str)]) -> String {
    format!(
        r#"<html><body><main><div class="main-content__inner">
<a class="previous-page" href="/u/worker/payments">View all payments</a>
<header class="page-header"><h1 class="page-header__title">Payment overview</h1></header>
<table class="table-simple"><thead class="table-simple__thead"><th class="table-simple__th">Net pay</th>
 <th class="table-simple__th">Check date</th><th class="table-simple__th">Status</th></thead>
 <tr><td class="table-simple__td">{net}</td><td class="table-simple__td">{date}</td>
 <td class="table-simple__td"><span class="badge badge--success">Issued</span></td></tr></table>
{CARDS}
{earnings_tbl}{deductions_tbl}
{summary}
<h2 class="text-header-24">Payments</h2><table class="table"><thead class="table__thead"><tr class="table__tr">
 <th class="table__th">Paid via</th><th class="table__th">Status</th><th class="table__th">Amount</th></tr></thead>
 <tbody><tr class="table__tr"><td class="table__td">Direct deposit</td>
 <td class="table__td">Deposited into account XXXXXXXXXXXXX4321 on {date}</td><td class="table__td">{net}</td></tr></tbody></table>
{linked}
<p><a class="button" href="/u/worker/worker_payments/42/paystub.pdf">View PDF</a></p>
</div></main></body></html>"#,
        summary = two_col("Summary", summary),
        linked = two_col("Linked items", linked),
    )
}

fn wage_stub_html() -> String {
    stub(
        "$800.00",
        "Nov 23, 2026",
        &two_col("Earnings", &[("Gross pay", "$1,000.00")]),
        &two_col(
            "Deductions",
            &[
                ("FICA - EE Social Security", "$62.00"), ("Federal Income Tax", "$80.00"),
                ("FICA - EE Medicare", "$14.50"), ("California SDI", "$13.00"),
                ("California State Tax", "$25.50"), ("Union Dues", "$5.00"), ("Total deductions", "$200.00"),
            ],
        ),
        &[("Gross pay", "$1,000.00"), ("Total deductions", "$200.00"), ("Net pay", "$800.00")],
        &[(r#"<a href="/u/projects/111/timecards/555">Timecard Nov 8 - 14, 2026</a>"#, "$1,000.00")],
    )
}

fn kit_stub_html() -> String {
    stub(
        "$400.00",
        "Nov 16, 2026",
        "",
        "",
        &[("Gross pay", "$400.00"), ("Total deductions", "$0.00"), ("Net pay", "$400.00")],
        &[
            (r#"<a href="/u/projects/111/kit-rentals/777">Kit/box fee</a>"#, "$200.00"),
            (r#"<a href="/u/projects/111/expenses/778">Other expense</a>"#, "$200.00"),
        ],
    )
}

const TIMECARD_HTML: &str = r#"
<div class="timecard-summary" id="versioned_breakdown_payable_shift_1">
 <p class="timecard-summary__title">Mon, Nov 10</p><p class="timecard-summary__gross-wages-amt">$400.00</p>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Time Worked</p><p class="timecard-summary__item-data">11 hrs</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Rate</p><p class="timecard-summary__item-data"></p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Standard Wages</p>
  <p class="timecard-summary__item-data">$300.00 • 10 hrs @ $30.0000/h</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Overtime Wages</p>
  <p class="timecard-summary__item-data">$45.00 • 1 hrs @ $45.0000/h (1.5x)</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Meal Penalties</p><p class="timecard-summary__item-data">$55.00</p></div>
</div>
<div class="timecard-summary" id="versioned_breakdown_payable_shift_2">
 <p class="timecard-summary__title">Tue, Nov 11</p><p class="timecard-summary__gross-wages-amt">$600.00</p>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Standard Wages</p>
  <p class="timecard-summary__item-data">$300.00 • 10 hrs @ $30.0000/h</p></div>
 <div class="timecard-summary__item"><p class="timecard-summary__item-title">Overtime Wages</p>
  <p class="timecard-summary__item-data">$90.00 • 2 hrs @ $45.0000/h (1.5x)</p>
  <p class="timecard-summary__item-data">$210.00 • 3 hr 30 m @ $60.0000/h (2.0x)</p></div>
</div>"#;

const PAGINATED_HTML: &str = r#"<div class="wb-pagination" data-wb--pagination--component-total-pages-value="3"></div>"#;

fn set(v: &mut Value, k: &str, x: Value) {
    v.as_object_mut().unwrap().insert(k.into(), x);
}

// ── unit: parse_paystub ──────────────────────────────────────────────────

#[test]
fn parse_wage_stub() {
    let s = earn::parse_paystub(&wage_stub_html());
    assert_eq!((&s["gross"], &s["total_deductions"], &s["net"], &s["net_pay"]), (&json!(1000.0), &json!(200.0), &json!(800.0), &json!(800.0)));
    assert!(s["check_date_iso"] == "2026-11-23" && s["status"] == "Issued");
    assert!(s["entity"] == "Acme Films LLC" && s["project"] == "Test Spot" && s["job_title"] == "1st AC");
    assert!(s["payroll_employer"] == "TakeOne Network Corp. DBA Wrapbook" && s["classification"] == "Employee");
    let cats: Vec<&str> = s["deductions"].as_array().unwrap().iter().map(|d| d["category"].as_str().unwrap()).collect();
    assert_eq!(cats, ["social_security", "federal_income_tax", "medicare", "state_disability", "state_income_tax", "deduction"]);
    assert!(s["taxes_total"] == 195.0 && s["other_deductions_total"] == 5.0 && s["unitemized_deductions"] == 0.0);
    assert_eq!(s["earnings"], json!([{"label": "Gross pay", "amount": 1000.0}]));
    let li = &s["linked_items"][0];
    assert!(li["type"] == "wages" && li["project_id"] == 111 && li["item_id"] == 555);
    assert_eq!((&s["period_start"], &s["period_end"]), (&json!("2026-11-08"), &json!("2026-11-14")));
    assert_eq!(s["check"], json!({"net_matches": true, "linked_items_total": 1000.0, "linked_matches_gross": true}));
    assert!(s["pdf"] == "/u/worker/worker_payments/42/paystub.pdf" && s["ytd"].is_null());
}

#[test]
fn parse_stub_masks_personal_data() {
    let s = earn::parse_paystub(&wage_stub_html());
    let blob = s.to_string();
    assert!(!blob.contains("Doe, Jane") && !blob.contains("1 Test St") && !blob.contains("XXXX"));
    assert_eq!(
        s["payments"],
        json!([{"method": "Direct deposit", "status": "Deposited into account ****4321 on Nov 23, 2026",
                "account_last4": "4321", "amount": 800.0, "deposited_on": "2026-11-23"}])
    );
}

#[test]
fn parse_kit_only_stub() {
    let s = earn::parse_paystub(&kit_stub_html());
    assert!(s["earnings"] == json!([]) && s["deductions"] == json!([]) && s["taxes_total"] == 0.0);
    let types: Vec<&str> = s["linked_items"].as_array().unwrap().iter().map(|i| i["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["kit_rental", "expense"]);
    assert!(s["kit_total"] == 200.0 && s["allowances_total"] == 400.0);
    assert!(s["period_start"].is_null() && s["check"]["net_matches"] == true);
}

#[test]
fn parse_empty_page() {
    let s = earn::parse_paystub("<html><body><p>nothing</p></body></html>");
    assert!(s["gross"].is_null() && s["net"].is_null() && s["linked_items"] == json!([]));
}

#[test]
fn classify_deduction() {
    for (label, cat) in [
        ("Federal Income Tax", "federal_income_tax"), ("FICA - EE Social Security", "social_security"),
        ("FICA - EE Medicare", "medicare"), ("Additional Medicare", "medicare"), ("California SDI", "state_disability"),
        ("New Jersey FLI", "state_disability"), ("California State Tax", "state_income_tax"),
        ("New York City Local Tax", "local_tax"), ("Union Dues", "deduction"), ("Some Other Tax", "other_tax"),
    ] {
        assert_eq!(earn::classify_deduction(label), cat, "{label}");
    }
}

#[test]
fn parse_period() {
    let p = |a: &str, b: &str| (Some(a.to_string()), Some(b.to_string()));
    assert_eq!(earn::parse_period("Timecard Nov 8 - 14, 2026"), p("2026-11-08", "2026-11-14"));
    assert_eq!(earn::parse_period("Timecard Oct 26 - Nov 1, 2026"), p("2026-10-26", "2026-11-01"));
    assert_eq!(earn::parse_period("Timecard Dec 28 - Jan 3, 2027"), p("2026-12-28", "2027-01-03"));
    assert_eq!(earn::parse_period("Timecard Dec 27, 2026 - Jan 2, 2027"), p("2026-12-27", "2027-01-02"));
    assert_eq!(earn::parse_period("Kit/box fee"), (None, None));
}

#[test]
fn parse_date() {
    assert_eq!(earn::parse_date(Some("Nov 05, 2026")).as_deref(), Some("2026-11-05"));
    assert_eq!(earn::parse_date(Some("garbage")), None);
    assert_eq!(earn::parse_date(None), None);
    assert_eq!(earn::parse_date(Some("11/5/2026")).as_deref(), Some("2026-11-05"));
    assert_eq!(earn::parse_date(Some("September 3, 2026")).as_deref(), Some("2026-09-03"));
}

// ── unit: timecard wage lines ────────────────────────────────────────────

#[test]
fn wage_lines_keep_every_overtime_row() {
    let lines = earn::wage_lines(&earn::parse_timecard_wages(TIMECARD_HTML));
    let by: std::collections::HashMap<&str, &Value> =
        lines.as_array().unwrap().iter().map(|l| (l["label"].as_str().unwrap(), l)).collect();
    let mut names: Vec<&str> = by.keys().copied().collect();
    names.sort();
    assert_eq!(names, ["Meal penalties", "Overtime 1.5x", "Overtime 2.0x", "Regular"]);
    assert!(by["Regular"]["amount"] == 600.0 && by["Regular"]["hours"] == 20.0);
    assert!(by["Overtime 1.5x"]["amount"] == 135.0 && by["Overtime 1.5x"]["hours"] == 3.0);
    assert!(by["Overtime 2.0x"]["amount"] == 210.0 && by["Overtime 2.0x"]["hours"] == 3.5);
    assert!(by["Meal penalties"]["amount"] == 55.0 && by["Meal penalties"]["type"] == "meal_penalty");
    let total: f64 = by.values().map(|l| l["amount"].as_f64().unwrap()).sum();
    assert_eq!((total * 100.0).round() / 100.0, 1000.0);
}

#[test]
fn detail_follows_linked_items() {
    let mut st = earn::parse_paystub(&wage_stub_html());
    let mut fetch = |path: &str, _frame: Option<&str>| -> wrapbook_cli::error::Result<String> {
        assert!(path.contains("/timecards/"), "{path}");
        Ok(TIMECARD_HTML.to_string())
    };
    earn::detail_with(&mut fetch, &mut st).unwrap();
    assert!(st["check"]["detail_matches_gross"] == true && st["detail_notes"] == json!([]));
    let types: Vec<&str> = st["earnings_detail"].as_array().unwrap().iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["regular", "overtime", "meal_penalty", "overtime"]);
}

// ── unit: summary / export / files ───────────────────────────────────────

fn stubs() -> Vec<Value> {
    let mut a = earn::parse_paystub(&wage_stub_html());
    set(&mut a, "payment_id", json!(1));
    set(&mut a, "issued_iso", json!("2026-11-23"));
    let mut b = earn::parse_paystub(&kit_stub_html());
    set(&mut b, "payment_id", json!(2));
    set(&mut b, "issued_iso", json!("2026-11-16"));
    let big_html = kit_stub_html()
        .replace("Acme Films LLC", "Big Kit Co")
        .replace("$200.00", "$1,000.00")
        .replace("$400.00", "$2,000.00")
        .replace("Nov 16, 2026", "Oct 1, 2026");
    let mut big = earn::parse_paystub(&big_html);
    set(&mut big, "payment_id", json!(3));
    set(&mut big, "issued_iso", json!("2026-10-01"));
    vec![a, b, big]
}

#[test]
fn summarize_totals_and_w9_flag() {
    let s = earn::summarize(&stubs(), 2026);
    let t = &s["totals"];
    assert_eq!((&t["payments"], &t["gross"], &t["taxes"], &t["net"]), (&json!(3), &json!(3400.0), &json!(195.0), &json!(3200.0)));
    assert!(t["kit_rentals"] == 1200.0 && t["wages"] == 1000.0 && t["other_allowances"] == 1200.0);
    let ents: std::collections::HashMap<&str, &Value> =
        s["entities"].as_array().unwrap().iter().map(|e| (e["entity"].as_str().unwrap(), e)).collect();
    assert!(ents["Acme Films LLC"]["payments"] == 2 && ents["Acme Films LLC"]["kit_rentals"] == 200.0);
    assert_eq!(ents["Acme Films LLC"]["w9_1099_misc"], false);
    assert!(ents["Big Kit Co"]["kit_rentals"] == 1000.0 && ents["Big Kit Co"]["w9_1099_misc"] == false);
    assert_eq!(ents["Acme Films LLC"]["projects"][0]["project"], "Test Spot");
    assert_eq!(ents["Acme Films LLC"]["by_tax"]["federal_income_tax"], 80.0);
    assert!(s["w9_1099_misc_entities"] == json!([]) && s["unreconciled"] == json!([]));
}

#[test]
fn w9_threshold_at_exactly_2000() {
    let mut st = stubs();
    st[2]["linked_items"][0]["amount"] = json!(2000.0);
    let s = earn::summarize(&st, 2026);
    assert_eq!(s["w9_1099_misc_entities"], json!(["Big Kit Co"]));
}

#[test]
fn export_rows_sum_to_net_and_csv() {
    let st = stubs();
    let rows = earn::export_rows(&st);
    assert_eq!(rows[0]["date"], "2026-10-01"); // sorted by date
    let mut by: std::collections::BTreeMap<i64, f64> = Default::default();
    for r in &rows {
        let e = by.entry(r["payment_id"].as_i64().unwrap()).or_insert(0.0);
        *e = ((*e + r["amount"].as_f64().unwrap()) * 100.0).round() / 100.0;
    }
    assert_eq!(by, [(1, 800.0), (2, 400.0), (3, 2000.0)].into_iter().collect());
    let wage: Vec<&Value> = rows.iter().filter(|r| r["payment_id"] == 1).collect();
    let kinds: Vec<&str> = wage.iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["earning", "tax", "tax", "tax", "tax", "tax", "deduction"]);
    assert!(wage[0]["type"] == "wages" && wage[0]["period_start"] == "2026-11-08");
    let csv_text = earn::render_export(&rows, "csv").unwrap();
    assert!(csv_text.starts_with(&format!("{}\r\n", earn::EXPORT_COLUMNS.join(","))));
    assert_eq!(csv_text.matches("\r\n").count(), rows.len() + 1);
    assert_eq!(csv_text.matches('\n').count(), rows.len() + 1);
    let first = csv_text.split("\r\n").nth(1).unwrap();
    assert!(first.starts_with("2026-10-01,3,Big Kit Co,Test Spot,earning,kit_rental,Kit/box fee,1000.0,,"), "{first}");
    let json_text = earn::render_export(&rows, "json").unwrap();
    assert_eq!(serde_json::from_str::<Value>(&json_text).unwrap(), Value::Array(rows));
}

#[test]
fn export_prefers_detail_lines() {
    let mut st = earn::parse_paystub(&wage_stub_html());
    set(&mut st, "earnings_detail", json!([
        {"type": "regular", "label": "Regular", "amount": 700.0},
        {"type": "overtime", "label": "Overtime 1.5x", "amount": 300.0},
    ]));
    let rows = earn::export_rows(&[st]);
    let types: Vec<&str> = rows.iter().filter(|r| r["kind"] == "earning").map(|r| r["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["regular", "overtime"]);
}

#[test]
fn unitemized_deductions_kept() {
    let html = kit_stub_html().replace("$0.00", "$1.50").replace(
        "Net pay</td><td class=\"table__td\">$400.00",
        "Net pay</td><td class=\"table__td\">$398.50",
    );
    let st = earn::parse_paystub(&html);
    assert_eq!(st["unitemized_deductions"], 1.5);
    let rows = earn::export_rows(&[st]);
    assert_eq!(rows.last().unwrap()["type"], "unitemized");
    let total: f64 = rows.iter().map(|r| r["amount"].as_f64().unwrap()).sum();
    assert_eq!((total * 100.0).round() / 100.0, 398.5);
}

#[test]
fn stub_filename_and_pages() {
    assert_eq!(
        earn::stub_filename(&json!({"id": 9, "issued_iso": "2026-11-23", "entity": "Stone & Feather, Inc"})),
        "2026-11-23-Stone-Feather-Inc-9.pdf"
    );
    assert_eq!(earn::stub_filename(&json!({"id": 9, "issued_iso": null, "entity": null})), "undated-unknown-9.pdf");
    assert_eq!(earn::total_pages(PAGINATED_HTML), Some(3));
    assert_eq!(earn::total_pages("<p></p>"), None);
    let pays = vec![json!({"issued_iso": "2026-01-02"}), json!({"issued_iso": "2025-12-31"}), json!({"issued_iso": null})];
    assert_eq!(earn::payments_for_year(&pays, 2026), vec![pays[0].clone()]);
}

#[test]
fn json_export_is_ascii_like_python() {
    let rows = vec![json!({"label": "Caf\u{e9} \u{1f3ac}"})];
    assert!(earn::render_export(&rows, "json").unwrap().contains("Caf\\u00e9 \\ud83c\\udfac"));
}

#[test]
fn empty_sums_stay_int_zero_like_python() {
    let s = earn::parse_paystub(&kit_stub_html());
    assert_eq!(s["taxes_total"].to_string(), "0");
    assert_eq!(s["other_deductions_total"].to_string(), "0");
    assert_eq!(s["kit_total"].to_string(), "200.0");
}

#[test]
fn cli_registers_earnings_group() {
    let dir = std::env::temp_dir().join(format!("wbcli-earn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wrapbook-cli"))
        .args(["earnings", "--help"])
        .env("WRAPBOOK_CLI_HOME", &dir)
        .env("WRAPBOOK_CLI_SESSION", dir.join("session.json"))
        .env("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    for c in ["stub", "summary", "export", "stubs"] {
        assert!(text.contains(c), "{c}");
    }
}
