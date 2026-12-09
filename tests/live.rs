//! Live tests: the built binary against the real Wrapbook, through the dedicated logged-in Chrome.
//!
//! Run with: `cargo test --test live -- --ignored --test-threads=1` (slow: every command loads pages).
//!
//! Safety rules, enforced in `run()`:
//! - No command ever gets `--apply` or `--confirm`; writes are exercised only as dry runs.
//! - Every invocation uses a fresh temp dir as `WRAPBOOK_CLI_HOME`/`WRAPBOOK_CLI_SESSION`, which has no
//!   `writes_verified`, so the CLI's own gates would refuse a write anyway. `~/.config/wrapbook-cli` is never read.
//! - Dry-run tests re-read the draft afterwards and assert nothing changed.
//! - No skips: when the account lacks the data a test needs, it fails with a message saying what to set.
//!
//! Targets (a draft timecard, paid timecards, a kit fee...) are discovered at runtime from whichever account the
//! Chrome is logged in to. Override any of them with:
//!   WRAPBOOK_TEST_PROJECT + WRAPBOOK_TEST_TIMECARD   an editable draft timecard
//!   WRAPBOOK_TEST_PAID          "pid/sid,pid/sid"    paid timecards with days
//!   WRAPBOOK_TEST_KIT           "pid/kit_id"         an existing kit/box fee
//!   WRAPBOOK_TEST_ALLOWANCES    "pid/sid"            a timecard with several allowances
//!   WRAPBOOK_TEST_CONTRACTOR    pid                  an "Invoice based payment" project
//!   WRAPBOOK_TEST_EMPLOYEE      pid                  an employee project
//!   WRAPBOOK_TEST_WIZARD        wizard id            an open onboarding wizard (default: found via `onboarding status`)
//! Nothing account-specific lives in this file, and tests never print payload values.

use chrono::{Duration, NaiveDate};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_wrapbook-cli");

// ── harness ──────────────────────────────────────────────────────────────

/// A fresh temp dir, removed on drop. Doubles as the CLI's state dir.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!("wb-live-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(home: &Path, args: &[&str]) -> Output {
    assert!(
        args.iter().all(|a| !matches!(*a, "--apply" | "--confirm")),
        "live tests never pass --apply or --confirm"
    );
    assert!(home.starts_with(std::env::temp_dir()), "live tests only use a fresh temp dir as the CLI home");
    Command::new(BIN)
        .args(args)
        .env("WRAPBOOK_CLI_HOME", home)
        .env("WRAPBOOK_CLI_SESSION", home.join("session.json"))
        .env_remove("WRAPBOOK_ALLOW_UNVERIFIED")
        .output()
        .expect("failed to run wrapbook-cli")
}

fn label(args: &[&str]) -> String {
    args.iter().take(2).copied().collect::<Vec<_>>().join(" ")
}

/// Run `wrapbook-cli --json <args>` and return the parsed stdout. Fails with the command group and the CLI's error.
fn j(home: &Path, args: &[&str]) -> Value {
    try_j(home, args).unwrap_or_else(|e| panic!("`{}` failed: {e}", label(args)))
}

fn try_j(home: &Path, args: &[&str]) -> Result<Value, String> {
    let mut full = vec!["--json"];
    full.extend_from_slice(args);
    let out = run(home, &full);
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let msg = serde_json::from_str::<Value>(&stdout)
            .ok()
            .and_then(|v| v["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| String::from_utf8_lossy(&out.stderr).trim().to_string());
        return Err(format!("exit {:?}: {}", out.status.code(), msg.chars().take(300).collect::<String>()));
    }
    serde_json::from_str(&stdout).map_err(|e| format!("stdout is not JSON ({e})"))
}

fn arr<'a>(v: &'a Value, what: &str) -> &'a Vec<Value> {
    v.as_array().unwrap_or_else(|| panic!("{what} is not an array"))
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn id(v: i64) -> String {
    v.to_string()
}

fn is_pdf(path: &Path) -> bool {
    let data = std::fs::read(path).unwrap_or_default();
    data.starts_with(b"%PDF-") && data.len() > 1024
}

// ── live targets ─────────────────────────────────────────────────────────

#[derive(Default, Debug)]
struct Targets {
    draft: Option<(i64, i64)>,
    paid: Vec<(i64, i64)>,
    /// (project, kit id, submission it sits on when discovered)
    kit: Option<(i64, i64, Option<i64>)>,
    allowances: Option<(i64, i64)>,
    contractor: Option<i64>,
    employee: Option<i64>,
}

fn pair(v: &str) -> (i64, i64) {
    let (a, b) = v.split_once('/').unwrap_or_else(|| panic!("bad WRAPBOOK_TEST_* pair (want pid/id)"));
    (a.trim().parse().expect("bad project id"), b.trim().parse().expect("bad id"))
}

fn kit_id_from_href(href: &str) -> Option<i64> {
    let parts: Vec<&str> = href.trim_end_matches('/').split('/').collect();
    let n = parts.len();
    (n >= 2 && parts[n - 2] == "kit-rentals").then(|| parts[n - 1].parse().ok()).flatten()
}

fn discover() -> Targets {
    let home = TempDir::new();
    let mut t = Targets::default();
    let projects = j(home.path(), &["project", "list"]);
    for p in arr(&projects["current"], "current projects") {
        let pid = p["id"].as_i64().unwrap_or(0);
        if t.contractor.is_none() && s(&p["rate"]).to_lowercase().starts_with("invoice") {
            t.contractor = Some(pid);
        }
        if t.employee.is_none() && s(&p["deal"]).starts_with("Employee") {
            t.employee = Some(pid);
        }
    }
    let subs = j(home.path(), &["status", "submissions"]);
    let mut best_allowances = 0;
    for sub in arr(&subs, "submissions") {
        let pid = sub["project_id"].as_i64().unwrap_or(0);
        let sid = sub["id"].as_i64().unwrap_or(0);
        if sub["editable"] == true && t.draft.is_none() {
            t.draft = Some((pid, sid));
        }
        if s(&sub["status"]) == "Paid" && sub["days"].as_f64().unwrap_or(0.0) > 0.0 && t.paid.len() < 2 {
            t.paid.push((pid, sid));
        }
        let n: i64 = s(&sub["allowances"]).parse().unwrap_or(0);
        if n > 0 && (t.kit.is_none() || (n > best_allowances && best_allowances < 2)) {
            let tc = j(home.path(), &["timecard", "show", &id(sid), "--project", &id(pid)]);
            if n > best_allowances {
                best_allowances = n;
                t.allowances = Some((pid, sid));
            }
            if t.kit.is_none() {
                for a in arr(&tc["allowances"], "allowances") {
                    if let Some(k) = kit_id_from_href(s(&a["href"])) {
                        t.kit = Some((pid, k, Some(sid)));
                        break;
                    }
                }
            }
        }
    }
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    if let (Some(p), Some(tc)) = (env("WRAPBOOK_TEST_PROJECT"), env("WRAPBOOK_TEST_TIMECARD")) {
        t.draft = Some((p.parse().unwrap(), tc.parse().unwrap()));
    }
    if let Some(v) = env("WRAPBOOK_TEST_PAID") {
        t.paid = v.split(',').map(pair).collect();
    }
    if let Some(v) = env("WRAPBOOK_TEST_KIT") {
        let (p, k) = pair(&v);
        t.kit = Some((p, k, None));
    }
    if let Some(v) = env("WRAPBOOK_TEST_ALLOWANCES") {
        t.allowances = Some(pair(&v));
    }
    if let Some(v) = env("WRAPBOOK_TEST_CONTRACTOR") {
        t.contractor = v.parse().ok();
    }
    if let Some(v) = env("WRAPBOOK_TEST_EMPLOYEE") {
        t.employee = v.parse().ok();
    }
    t
}

fn targets() -> &'static Targets {
    static T: OnceLock<Targets> = OnceLock::new();
    T.get_or_init(discover)
}

impl Targets {
    fn draft(&self) -> (i64, i64) {
        self.draft.expect("No editable draft timecard on any current project (set WRAPBOOK_TEST_PROJECT and WRAPBOOK_TEST_TIMECARD)")
    }
    fn paid(&self) -> &[(i64, i64)] {
        assert!(!self.paid.is_empty(), "No paid timecard with days found (set WRAPBOOK_TEST_PAID=pid/sid,pid/sid)");
        &self.paid
    }
    fn kit(&self) -> (i64, i64, Option<i64>) {
        self.kit.expect("No kit/box fee found on current projects (set WRAPBOOK_TEST_KIT=pid/kit_id)")
    }
    fn allowances(&self) -> (i64, i64) {
        self.allowances.expect("No timecard with allowances found (set WRAPBOOK_TEST_ALLOWANCES=pid/sid)")
    }
    fn contractor(&self) -> i64 {
        self.contractor.expect("No contractor (\"Invoice based payment\") project found (set WRAPBOOK_TEST_CONTRACTOR=pid)")
    }
    fn employee(&self) -> i64 {
        self.employee.expect("No employee project found (set WRAPBOOK_TEST_EMPLOYEE=pid)")
    }
}

// ── draft helpers ────────────────────────────────────────────────────────

fn day(d: &str) -> NaiveDate {
    NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap_or_else(|_| panic!("not a date: {d}"))
}

/// Pin the draft in `home`, returning the week's start date (from `timecard use`).
fn pin_draft(home: &Path) -> NaiveDate {
    let (pid, sid) = targets().draft();
    j(home, &["project", "use", &id(pid)]);
    let used = j(home, &["timecard", "use", &id(sid)]);
    assert_eq!(used["editable"], true, "the draft target is not editable");
    day(s(&used["week_start"]))
}

/// Everything a dry run must leave alone: the dashboard row, the computed timecard, allowances and notes.
fn snapshot(home: &Path, pid: i64, sid: i64) -> Value {
    let (p, t) = (id(pid), id(sid));
    let dash = j(home, &["project", "show", &p]);
    let row = arr(&dash["submissions"], "submissions").iter().find(|r| r["id"] == json!(sid)).cloned().unwrap_or(Value::Null);
    json!({
        "row": row,
        "timecard": j(home, &["timecard", "show", &t, "--project", &p]),
        "allowances": j(home, &["allowance", "list", &t, "--project", &p]),
        "notes": j(home, &["notes", "list", &t, "--project", &p]),
    })
}

fn form_map(form: &Value) -> Vec<(String, String)> {
    arr(&form["form_data"], "form_data").iter().map(|kv| (s(&kv[0]).to_string(), s(&kv[1]).to_string())).collect()
}

fn values<'a>(fd: &'a [(String, String)], key: &str) -> Vec<&'a str> {
    fd.iter().filter(|(k, _)| k == key).map(|(_, v)| v.as_str()).collect()
}

/// Index of the shift row for `date` in a timecard save form.
fn shift_index(fd: &[(String, String)], date: &str) -> String {
    let (k, _) = fd
        .iter()
        .find(|(k, v)| k.starts_with("payables_submission[shifts_attributes][") && k.ends_with("][date]") && v == date)
        .unwrap_or_else(|| panic!("date not in the form data"));
    k.trim_start_matches("payables_submission[shifts_attributes][").trim_end_matches("][date]").to_string()
}

fn shift_key(idx: &str, field: &str) -> String {
    format!("payables_submission[shifts_attributes][{idx}][{field}]")
}

// ── reads ────────────────────────────────────────────────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn cdp_and_login() {
    let home = TempDir::new();
    let b = j(home.path(), &["browser", "status"]);
    assert_eq!(b["running"], true);
    assert!(s(&b["browser"]).starts_with("Chrome") || s(&b["browser"]).starts_with("HeadlessChrome"));
    assert_eq!(j(home.path(), &["auth", "status"])["logged_in"], true);
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn auth_login_already_logged_in() {
    let home = TempDir::new();
    let t = std::time::Instant::now();
    let r = j(home.path(), &["auth", "login", "--timeout", "30"]);
    assert_eq!(r["logged_in"], true);
    assert_eq!(r["already"], true);
    assert!(t.elapsed().as_secs() < 20, "should return immediately when already logged in");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn projects() {
    let home = TempDir::new();
    let d = j(home.path(), &["project", "list", "--past"]);
    let current = arr(&d["current"], "current");
    assert!(!current.is_empty());
    for p in current {
        assert!(p["id"].is_i64());
        for k in ["name", "company", "rate"] {
            assert!(!s(&p[k]).is_empty(), "project missing {k}");
        }
    }
    assert!(arr(&d["past"], "past").iter().all(|p| p["id"].is_i64()));
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn dashboard() {
    let home = TempDir::new();
    let (pid, _) = targets().paid()[0];
    let d = j(home.path(), &["project", "show", &id(pid)]);
    let subs = arr(&d["submissions"], "submissions");
    assert!(!subs.is_empty());
    for r in subs {
        assert!(r["id"].is_i64() && !s(&r["status"]).is_empty() && r["gross"].is_f64());
    }
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn paid_timecard_gross_matches() {
    let home = TempDir::new();
    for &(pid, sid) in targets().paid() {
        let t = j(home.path(), &["timecard", "show", &id(sid), "--project", &id(pid)]);
        let days = arr(&t["days"], "days");
        assert!(!days.is_empty(), "paid timecard has no days");
        for d in days {
            // Day-rate deals record worked days only, so times may be absent; never a start without an end.
            assert_eq!(d["times"]["Start"].is_string(), d["times"]["End"].is_string());
        }
        let total: f64 = days.iter().map(|d| d["gross"].as_f64().unwrap_or(0.0)).sum();
        let allowances: f64 = arr(&t["allowances"], "allowances").iter().map(|a| a["total"].as_f64().unwrap_or(0.0)).sum();
        let gross = t["gross"].as_f64().expect("timecard gross");
        assert!((total + allowances - gross).abs() < 0.02, "gross does not equal day wages plus allowances");
    }
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn draft_shape() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let week_start = pin_draft(home.path());
    let types = j(home.path(), &["allowance", "types", &id(sid), "--project", &id(pid)]);
    let types = arr(&types, "allowance types");
    assert!(!types.is_empty());
    assert!(types.iter().any(|t| s(&t["kind"]) == "kit-rentals"), "kit/box fees not enabled on the draft");
    // The save form lists the seven days of the week.
    let d1 = (week_start + Duration::days(1)).to_string();
    j(home.path(), &["timecard", "set-day", &d1, "--start", "8am", "--end", "7pm"]);
    let form = j(home.path(), &["timecard", "save"]);
    let fd = form_map(&form);
    assert!(!shift_index(&fd, &d1).is_empty());
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn open_weeks() {
    let home = TempDir::new();
    let (pid, _) = targets().draft();
    let weeks = j(home.path(), &["week", "list", "--project", &id(pid)]);
    for w in arr(&weeks, "weeks") {
        let d = s(&w["start_date"]);
        assert!(d.len() == 10 && d.as_bytes()[4] == b'-', "bad start_date");
    }
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn new_week_dry_run_creates_nothing() {
    let home = TempDir::new();
    let (pid, _) = targets().draft();
    let weeks = j(home.path(), &["week", "list", "--project", &id(pid)]);
    let weeks = arr(&weeks, "weeks");
    assert!(!weeks.is_empty(), "no open weeks on the draft's project to dry-run `week new`");
    let before = j(home.path(), &["project", "show", &id(pid)]);
    let start = s(&weeks[0]["start_date"]).to_string();
    let res = j(home.path(), &["week", "new", &start, "--project", &id(pid)]);
    assert_eq!(res["applied"], false);
    assert_eq!(j(home.path(), &["project", "show", &id(pid)])["submissions"], before["submissions"]);
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn payments_and_paystub() {
    let home = TempDir::new();
    let pays = j(home.path(), &["status", "payments"]);
    let pays = arr(&pays, "payments");
    assert!(!pays.is_empty() && pays[0]["net_pay"].is_f64() && pays[0]["id"].is_i64());
    let out = home.join("stub.pdf");
    let res = j(home.path(), &["status", "paystub", &id(pays[0]["id"].as_i64().unwrap()), "-o", out.to_str().unwrap()]);
    assert!(res["bytes"].as_u64().unwrap_or(0) > 1024);
    assert!(is_pdf(&out), "paystub is not a PDF");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn export_week() {
    let home = TempDir::new();
    let (pid, sid) = targets().paid()[0];
    let (p, t) = (id(pid), id(sid));
    let tc = j(home.path(), &["timecard", "show", &t, "--project", &p]);
    let csv_path = home.join("week.csv");
    j(home.path(), &["export", "week", &t, "--project", &p, "--format", "csv", "-o", csv_path.to_str().unwrap()]);
    let mut rdr = csv::Reader::from_path(&csv_path).unwrap();
    let header: Vec<String> = rdr.headers().unwrap().iter().map(String::from).collect();
    assert_eq!(&header[..3], ["week_ending", "day", "start"]);
    assert_eq!(rdr.records().count(), arr(&tc["days"], "days").len() + arr(&tc["allowances"], "allowances").len());
    let json_path = home.join("week.json");
    j(home.path(), &["export", "week", &t, "--project", &p, "--format", "json", "-o", json_path.to_str().unwrap()]);
    let v: Value = serde_json::from_slice(&std::fs::read(&json_path).unwrap()).unwrap();
    assert_eq!(arr(&v["days"], "days").len(), arr(&tc["days"], "days").len());
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn kit_rental_detail() {
    let home = TempDir::new();
    let (pid, kit_id, sid) = targets().kit();
    let k = j(home.path(), &["allowance", "show", "kit", &id(kit_id), "--project", &id(pid)]);
    assert!(!s(&k["date"]).is_empty() && k["total"].is_f64());
    if let Some(sid) = sid {
        let list = j(home.path(), &["kit", "list", &id(sid), "--project", &id(pid)]);
        let row = arr(&list, "kit list").iter().find(|r| r["kit_id"] == json!(kit_id)).expect("kit fee missing from `kit list`");
        assert_eq!(row["total"], k["total"]);
        let tc = j(home.path(), &["timecard", "show", &id(sid), "--project", &id(pid)]);
        let a = arr(&tc["allowances"], "allowances").iter().find(|a| kit_id_from_href(s(&a["href"])) == Some(kit_id)).unwrap();
        assert_eq!(a["total"], k["total"]);
    }
}

// ── tax documents, onboarding, account (read-only) ───────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn tax_list_and_downloads() {
    let home = TempDir::new();
    let d = j(home.path(), &["tax", "list"]);
    assert!(arr(&d["withholding"], "withholding").iter().any(|w| s(&w["form"]) == "W-4"));
    let year_end = arr(&d["year_end"], "year_end");
    assert!(!year_end.is_empty(), "no year-end tax forms on the account");
    assert!(year_end.iter().all(|y| y["year"].is_i64() && y["id"].is_i64()));
    let latest = year_end.iter().map(|y| y["year"].as_i64().unwrap()).max().unwrap();

    let out = home.join("year-end");
    let saved = j(home.path(), &["tax", "download", "--year", &latest.to_string(), "-o", out.to_str().unwrap()]);
    let saved = arr(&saved, "saved");
    assert!(!saved.is_empty());
    for f in saved {
        assert!(s(&f["type"]) == "year-end" && f["year"] == json!(latest));
        assert!(is_pdf(Path::new(s(&f["path"]))), "tax document is not a PDF");
    }

    let out = home.join("withholding");
    let saved = j(home.path(), &["tax", "download", "--kind", "withholding", "-o", out.to_str().unwrap()]);
    let saved = arr(&saved, "saved");
    assert!(saved.iter().any(|f| s(&f["form"]) == "W-4"));
    assert!(saved.iter().all(|f| is_pdf(Path::new(s(&f["path"])))));
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn onboarding_and_docs() {
    let home = TempDir::new();
    let (pid, _) = targets().draft();
    let d = j(home.path(), &["onboarding", "status", "--project", &id(pid)]);
    assert!(d["account"].get("Payment Method").is_some());
    let p = &arr(&d["projects"], "projects")[0];
    assert_eq!(p["project_id"], json!(pid));
    assert!(!s(&p["onboarding"]).is_empty() && p["pending_signatures"].is_array());

    let out = home.join("docs");
    let saved = j(home.path(), &["docs", "download", &id(pid), "-o", out.to_str().unwrap()]);
    let saved = arr(&saved, "saved");
    assert!(!saved.is_empty(), "no start paperwork PDFs on the draft's project");
    assert!(saved.iter().all(|f| is_pdf(Path::new(s(&f["path"])))));
    assert!(j(home.path(), &["docs", "list", &id(pid)])["startwork"].is_array());
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn onboarding_wizard_flow_and_docs() {
    let home = TempDir::new();
    let wid = match std::env::var("WRAPBOOK_TEST_WIZARD").ok().and_then(|v| v.trim().parse::<i64>().ok()) {
        Some(w) => w,
        None => {
            let d = j(home.path(), &["onboarding", "status"]);
            arr(&d["projects"], "projects")
                .iter()
                .find_map(|p| p["wizard_id"].as_i64())
                .expect("No open onboarding wizard found (set WRAPBOOK_TEST_WIZARD=wizard_id)")
        }
    };
    let flow = j(home.path(), &["onboarding", "flow", &id(wid)]);
    assert!(s(&flow["at"]).contains("/u/worker-onboarding/w/"));
    let items = arr(&flow["items"], "items");
    for it in items {
        assert!(!s(&it["title"]).is_empty() && !s(&it["href"]).is_empty() && !s(&it["kind"]).is_empty());
        assert!(matches!(it["status"].as_str(), Some("pending" | "done") | None));
    }
    // Read-only download of the documents to sign (only when the wizard is on the Startwork step).
    let out = home.join("docs");
    let saved = j(home.path(), &["onboarding", "docs", &id(wid), "-o", out.to_str().unwrap()]);
    let n_sign = items.iter().filter(|i| s(&i["kind"]) == "sign_document").count();
    let saved = arr(&saved, "saved");
    assert_eq!(saved.len(), n_sign);
    assert!(saved.iter().all(|f| is_pdf(Path::new(s(&f["path"])))));
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn invites_and_pcards_read_only() {
    let home = TempDir::new();
    // `invite accept` is only ever run without --apply, and only when something is pending.
    let invites = j(home.path(), &["invite", "list"]);
    for inv in arr(&invites, "invites") {
        assert!(!s(&inv["token"]).is_empty() || !s(&inv["project"]).is_empty());
    }
    let pc = j(home.path(), &["pcard", "status"]);
    assert!(pc["available"].is_boolean() && pc["links"].is_array());
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn account_is_masked() {
    let home = TempDir::new();
    let d = j(home.path(), &["account", "show"]);
    let w = &d["worker"];
    assert!(!s(&w["name"]).is_empty() && s(&w["email"]).contains('\u{40}'));
    let ssn = s(&w["ssn"]);
    let b = ssn.as_bytes();
    assert!(b.len() == 11 && ssn.starts_with("***-**-") && b[7..].iter().all(u8::is_ascii_digit), "SSN is not masked");
    assert!(w.get("dob").is_none() && !d.to_string().contains("date_of_birth"));
    // No unmasked 9+ digit run anywhere in the account output.
    let dumped = d.to_string();
    let mut run = 0;
    for c in dumped.chars() {
        run = if c.is_ascii_digit() { run + 1 } else { 0 };
        assert!(run < 9, "unmasked 9+ digit number in account output");
    }
    assert_eq!(d["links"]["paid_sick_leave"], json!("/u/worker/paid-time-off"));

    let n = j(home.path(), &["account", "notifications"]);
    let n = arr(&n, "notifications");
    assert!(!n.is_empty() && n.iter().all(|x| x["enabled"].is_boolean() && !s(&x["label"]).is_empty()));
    let f = j(home.path(), &["account", "support-files"]);
    assert!(f["requests"].is_object() && f["shared_files"].is_object());
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn project_contacts() {
    let home = TempDir::new();
    let mut pids: Vec<i64> = targets().paid().iter().map(|p| p.0).collect();
    pids.push(targets().draft().0);
    pids.sort();
    pids.dedup();
    for pid in pids {
        let d = j(home.path(), &["project", "contacts", &id(pid)]);
        let contacts = arr(&d["contacts"], "contacts");
        assert!(!contacts.is_empty() && contacts.iter().all(|c| s(&c["email"]).contains('\u{40}')));
        assert_eq!(s(&d["agent_request_url"]), format!("/u/projects/{pid}/representation_request/new"));
    }
}

// ── sick leave, notes ────────────────────────────────────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn sick_leave_balances_and_dry_run() {
    let home = TempDir::new();
    let before = j(home.path(), &["sick-leave", "show"]);
    let companies = arr(&before["companies"], "companies");
    assert!(!companies.is_empty());
    let mut requestable = vec![];
    for c in companies {
        for k in ["accrued_ytd", "total_available", "pending", "used_ytd"] {
            assert!(c[k].is_null() || c[k].as_f64().unwrap() >= 0.0);
        }
        for p in arr(&c["projects"], "projects") {
            if !s(&p["request_url"]).is_empty() {
                requestable.push(p.clone());
            }
        }
    }
    assert!(!requestable.is_empty(), "no project with a 'Submit Sick Time' link on the Paid Sick Time page");
    // A dry run either returns the exact form data, or Wrapbook refuses the form for a reason it shows
    // on the page (`request_note`, e.g. a policy mismatch). Either way, nothing may change.
    let mut dry_runs = 0;
    for p in &requestable {
        let pid = id(p["project_id"].as_i64().unwrap());
        match try_j(home.path(), &["sick-leave", "request", "--date", "2026-01-05", "--hours", "0.1", "--notes", "dry run", "--project", &pid]) {
            Ok(res) => {
                assert_eq!(res["applied"], false);
                dry_runs += 1;
            }
            Err(e) => assert!(!s(&p["request_note"]).is_empty(), "sick-leave dry run failed without a reason on the page: {e}"),
        }
    }
    let _ = dry_runs;
    assert_eq!(j(home.path(), &["sick-leave", "show"]), before, "sick leave balances/history changed after a dry run");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn notes_read_and_dry_run() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let (p, t) = (id(pid), id(sid));
    let before = j(home.path(), &["notes", "list", &t, "--project", &p]);
    assert!(before["can_add"] == true && before["form_fields"] == json!(["payables_note[body]"]));
    assert_eq!(before["count"].as_u64().unwrap() as usize, arr(&before["notes"], "notes").len());

    let res = j(home.path(), &["notes", "add", "wrapbook-cli dry run, never posted", "--timecard", &t, "--project", &p]);
    assert_eq!(res["applied"], false);
    assert_eq!(form_map(&res).iter().find(|(k, _)| k == "payables_note[body]").map(|(_, v)| v.as_str()), Some("wrapbook-cli dry run, never posted"));
    let after = j(home.path(), &["notes", "list", &t, "--project", &p]);
    assert!(after["count"] == before["count"] && after["notes"] == before["notes"]);

    for &(pid, sid) in targets().paid() {
        let d = j(home.path(), &["notes", "list", &id(sid), "--project", &id(pid)]);
        assert!(d["can_add"] == false && s(&d["read_only_reason"]).contains("read-only"));
    }
    let (pp, ps) = targets().paid()[0];
    let err = try_j(home.path(), &["notes", "add", "x", "--timecard", &id(ps), "--project", &id(pp)]).unwrap_err();
    assert!(err.contains("read-only"), "adding a note to a paid timecard should be refused");
}

// ── dry-run writes on the real form ──────────────────────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn fill_two_days_dry_run() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let week_start = pin_draft(home.path());
    let before = snapshot(home.path(), pid, sid);
    let (d1, d2) = ((week_start + Duration::days(4)).to_string(), (week_start + Duration::days(5)).to_string());
    j(home.path(), &["timecard", "set-day", &d1, "--start", "8:00", "--end", "19:00", "--meal", "13:00-14:00"]);
    j(home.path(), &["timecard", "set-day", &d2, "--start", "7am", "--end", "7:30pm", "--meal", "1pm-1:30pm"]);

    let res = j(home.path(), &["timecard", "save"]);
    assert_eq!(res["applied"], false);
    assert_eq!(res["method"], "PATCH");
    assert_eq!(res["dates"], json!([d1, d2]));
    let fd = form_map(&res);
    let day_only: Vec<&str> = arr(&res["worked_day_only"], "worked_day_only").iter().map(s).collect();
    // Hourly deals send the times; day-rate deals send the worked-day mark only, and the dry run says so.
    assert_eq!(day_only.is_empty(), arr(&res["warnings"], "warnings").is_empty());
    let mut touched = vec![];
    for (date, end, meal) in [(&d1, "7:00PM", "1:00PM"), (&d2, "7:30PM", "1:00PM")] {
        let idx = shift_index(&fd, date);
        touched.push(idx.clone());
        assert_eq!(values(&fd, &shift_key(&idx, "_dirty")), ["1"]);
        if day_only.contains(&date.as_str()) {
            assert!(values(&fd, &shift_key(&idx, "detail_attributes][worked_day")).contains(&"1"));
            assert!(values(&fd, &shift_key(&idx, "detail_attributes][localized_start_at")).is_empty());
        } else {
            assert_eq!(values(&fd, &shift_key(&idx, "detail_attributes][localized_end_at")), [end]);
            assert_eq!(values(&fd, &shift_key(&idx, "detail_attributes][localized_meal_1_start_at")), [meal]);
        }
    }
    // Only the two staged days are touched.
    let mut rows: Vec<String> = fd
        .iter()
        .filter_map(|(k, _)| k.strip_prefix("payables_submission[shifts_attributes][").map(|r| r.split(']').next().unwrap().to_string()))
        .collect();
    rows.sort();
    rows.dedup();
    touched.sort();
    assert_eq!(rows, touched);
    // The dry run keeps the staged edits and saves nothing.
    let staged = j(home.path(), &["timecard", "staged"]);
    assert_eq!(arr(&staged["staged"], "staged").len(), 2);
    assert_eq!(snapshot(home.path(), pid, sid), before, "dry run changed the draft!");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn fill_rejects_date_outside_week() {
    let home = TempDir::new();
    pin_draft(home.path());
    j(home.path(), &["timecard", "set-day", "1999-01-01", "--start", "8am", "--end", "7pm"]);
    let err = try_j(home.path(), &["timecard", "save"]).unwrap_err();
    assert!(err.contains("not on this timecard"), "unexpected error: {err}");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn crewcall_workflow_dry_run() {
    // A Crew Call week remapped onto the draft's dates, staged, filled into the real form, not saved.
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let week_start = pin_draft(home.path());
    let before = snapshot(home.path(), pid, sid);
    let mut csv = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/crewcall_report.csv")).unwrap();
    let mut dates = vec![];
    for (i, old) in ["11/16/26", "11/17/26", "11/18/26"].iter().enumerate() {
        let d = week_start + Duration::days(1 + i as i64);
        csv = csv.replace(old, &d.format("%m/%d/%y").to_string());
        dates.push(d.to_string());
    }
    let file = home.join("report.csv");
    std::fs::write(&file, csv).unwrap();
    let staged = j(home.path(), &["import", "crewcall", file.to_str().unwrap(), "--stage"]);
    let staged_dates: Vec<String> = arr(&staged["days"], "days").iter().map(|d| s(&d["date"]).to_string()).collect();
    assert_eq!(staged_dates, dates);

    let res = j(home.path(), &["timecard", "save"]);
    assert_eq!(res["applied"], false);
    let fd = form_map(&res);
    let day_only: Vec<&str> = arr(&res["worked_day_only"], "worked_day_only").iter().map(s).collect();
    for date in &dates {
        let idx = shift_index(&fd, date);
        if !day_only.contains(&date.as_str()) {
            assert!(!values(&fd, &shift_key(&idx, "detail_attributes][localized_start_at")).is_empty());
        }
    }
    assert_eq!(snapshot(home.path(), pid, sid), before, "dry run changed the draft!");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn kit_dry_run_with_attachment() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let week_start = pin_draft(home.path());
    let before = snapshot(home.path(), pid, sid);
    let inv = home.join("inventory.csv");
    std::fs::write(&inv, "item,daily\nMonitor,250\n").unwrap();
    let date = (week_start + Duration::days(5)).to_string();
    let res = j(home.path(), &["kit", "add", "--date", &date, "--units", "2", "--daily", "250", "--items", "Monitor kit", "--file", inv.to_str().unwrap()]);
    assert_eq!(res["applied"], false);
    assert_eq!(res["date_value"], json!(date));
    let fd = form_map(&res);
    assert_eq!(values(&fd, "payable_kit_rental[date]"), [date.as_str()]);
    assert_eq!(values(&fd, "payable_kit_rental[units]"), ["2"]);
    assert_eq!(values(&fd, "payable_kit_rental[unit_amount]").iter().map(|v| v.parse::<f64>().unwrap()).collect::<Vec<_>>(), [250.0]);
    assert_eq!(values(&fd, "payable_kit_rental[notes]"), ["Monitor kit"]);
    assert!(values(&fd, "payable_kit_rental[append_files][]").iter().any(|v| v.contains("inventory.csv")));
    assert_eq!(snapshot(home.path(), pid, sid), before, "dry run changed the draft!");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn allowance_forms_and_dry_runs() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let week_start = pin_draft(home.path());
    let before = snapshot(home.path(), pid, sid);
    let types = j(home.path(), &["allowance", "types", &id(sid), "--project", &id(pid)]);
    let routes: Vec<String> = arr(&types, "types").iter().map(|t| s(&t["kind"]).to_string()).collect();
    assert!(!routes.is_empty());

    let date = (week_start + Duration::days(2)).to_string();
    let cli_kinds = [
        ("per-diem", "meal-per-diems"),
        ("mileage", "mileages"),
        ("wardrobe", "wardrobes"),
        ("car", "car-allowances"),
        ("cell-phone", "cell-phone-allowances"),
        ("computer", "computer-allowances"),
        ("living", "living-allowances"),
        ("meal", "meal-allowances"),
        ("expense", "expenses"),
        ("kit", "kit-rentals"),
    ];
    let mut forms = 0;
    for (kind, route) in cli_kinds {
        if !routes.iter().any(|r| r == route) {
            continue;
        }
        let f = j(home.path(), &["allowance", "form", "--kind", kind, "--date", &date, "--project", &id(pid), "--timecard", &id(sid)]);
        assert!(f["found"] == true && !arr(&f["fields"], "fields").is_empty(), "form for {kind} has no fields");
        assert_eq!(s(&f["kind"]), kind);
        forms += 1;
    }
    assert!(forms >= 2, "expected at least two enabled allowance kinds on the draft");

    let receipt = home.join("receipt.csv");
    std::fs::write(&receipt, "what,amount\nParking,22\n").unwrap();
    let rp = receipt.to_str().unwrap();
    let mut dry_runs = 0;
    if routes.iter().any(|r| r == "expenses") {
        let res = j(home.path(), &["allowance", "add", "--kind", "expense", "--date", &date, "--amount", "22", "--notes", "Parking", "--file", rp, "--project", &id(pid), "--timecard", &id(sid)]);
        assert_eq!(res["applied"], false);
        assert_eq!(res["method"], "POST");
        assert_eq!(res["allowance"]["total"], json!(22.0));
        dry_runs += 1;
    }
    if routes.iter().any(|r| r == "mileages") {
        let res = j(home.path(), &["allowance", "add", "--kind", "mileage", "--date", &date, "--miles", "10", "--file", rp, "--project", &id(pid), "--timecard", &id(sid)]);
        assert_eq!(res["applied"], false);
        assert!(res["mileage_amount"].as_f64().unwrap_or(0.0) > 0.0, "Wrapbook gave no mileage total");
        dry_runs += 1;
    }
    assert!(dry_runs >= 1, "neither expenses nor mileage are enabled on the draft's production");
    assert_eq!(snapshot(home.path(), pid, sid), before, "dry run changed the draft!");
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn allowance_read_views() {
    let home = TempDir::new();
    let (pid, sid) = targets().allowances();
    let list = j(home.path(), &["allowance", "list", &id(sid), "--project", &id(pid)]);
    let list = arr(&list, "allowances");
    assert!(!list.is_empty());
    for a in list {
        assert!(a["allowance_id"].is_i64() && !s(&a["kind"]).is_empty() && !s(&a["route"]).is_empty());
        assert_eq!(a["total"], a["row"]["total"]);
    }
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn submit_discovery_clicks_nothing() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    pin_draft(home.path());
    let before = snapshot(home.path(), pid, sid);
    let res = j(home.path(), &["timecard", "submit"]);
    assert_eq!(res["submitted"], false);
    assert!(res["submit_buttons"].is_array());
    assert_eq!(snapshot(home.path(), pid, sid), before);
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn agent_request_dry_run() {
    let home = TempDir::new();
    let pid = targets().employee();
    let res = j(home.path(), &["agent", "request", "agent@example.com", "--project", &id(pid)]);
    assert_eq!(res["applied"], false);
    assert_eq!(values(&form_map(&res), "representation_request[agent_email]"), ["agent@example.com"]);
}

// ── earnings ─────────────────────────────────────────────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn earnings_stub_summary_export() {
    let home = TempDir::new();
    let pays = j(home.path(), &["status", "payments"]);
    let pay = arr(&pays, "payments")[0].clone();
    let pay_id = pay["id"].as_i64().unwrap();
    let stub = j(home.path(), &["earnings", "stub", &id(pay_id)]);
    // net = gross - taxes - deductions, within a couple of cents
    let net = stub["net_pay"].as_f64().unwrap();
    assert!((stub["gross"].as_f64().unwrap() - stub["total_deductions"].as_f64().unwrap() - net).abs() <= 0.02);
    assert_eq!(stub["check"]["net_matches"], true);

    let year: i32 = s(&stub["check_date_iso"])[..4].parse().expect("check date year");
    let y = year.to_string();
    let summary = j(home.path(), &["earnings", "summary", "--year", &y]);
    assert_eq!(summary["matches_payments_list"], true, "year net differs from the payments list");
    let n = summary["totals"]["payments"].as_f64().unwrap();
    let t = &summary["totals"];
    assert!((t["gross"].as_f64().unwrap() - t["total_deductions"].as_f64().unwrap() - t["net"].as_f64().unwrap()).abs() <= 0.02 * n);

    let out = home.join("earnings.json");
    j(home.path(), &["earnings", "export", "--year", &y, "--format", "json", "-o", out.to_str().unwrap()]);
    let rows: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    let sum: f64 = arr(&rows, "rows").iter().filter(|r| r["payment_id"] == json!(pay_id)).map(|r| r["amount"].as_f64().unwrap_or(0.0)).sum();
    assert!((sum - net).abs() <= 0.02, "a stub's export rows must sum to its net");
}

// ── contractor invoices ──────────────────────────────────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn contractor_invoices() {
    let home = TempDir::new();
    let pid = targets().contractor();
    let list = j(home.path(), &["invoice", "list", "--project", &id(pid)]);
    let list = arr(&list, "invoices");
    assert!(!list.is_empty(), "no invoices on the contractor project");
    for row in list {
        let iid = id(row["invoice_id"].as_i64().unwrap());
        let d = j(home.path(), &["invoice", "show", &iid, "--project", &id(pid)]);
        assert!(d["invoice_based"] == true && !arr(&d["items"], "items").is_empty());
        assert!((d["gross"].as_f64().unwrap() - row["gross"].as_f64().unwrap()).abs() < 0.02);
    }
    // Every current invoice-based project is scanned by default.
    let all = j(home.path(), &["invoice", "list"]);
    assert!(list.iter().all(|r| arr(&all, "invoices").iter().any(|a| a["invoice_id"] == r["invoice_id"])));

    let weeks = j(home.path(), &["invoice", "weeks", "--project", &id(pid)]);
    assert_eq!(weeks["available"], true);
    let first = s(&arr(&weeks["weeks"], "weeks")[0]["start_date"]).to_string();
    let res = j(home.path(), &["invoice", "new", &first, "--project", &id(pid)]);
    assert_ne!(res["applied"], true);
    assert_eq!(j(home.path(), &["invoice", "list", "--project", &id(pid)]), json!(list));
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn paid_invoice_downloads_paystubs() {
    let home = TempDir::new();
    let pid = targets().contractor();
    let list = j(home.path(), &["invoice", "list", "--project", &id(pid)]);
    let paid = arr(&list, "invoices").iter().find(|i| s(&i["status"]) == "Paid").expect("no paid invoice on the contractor project").clone();
    let out = home.join("invoice.pdf");
    let res = j(home.path(), &["invoice", "download", &id(paid["invoice_id"].as_i64().unwrap()), "--project", &id(pid), "-o", out.to_str().unwrap()]);
    let files = arr(&res["files"], "files");
    assert!(!files.is_empty());
    assert!(files.iter().all(|f| is_pdf(Path::new(s(&f["path"])))));
}

// ── the CLI itself ───────────────────────────────────────────────────────

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn help_version_and_json_errors() {
    let home = TempDir::new();
    let help = run(home.path(), &["--help"]);
    assert!(String::from_utf8_lossy(&help.stdout).contains("timecard"));
    let ver = run(home.path(), &["--version"]);
    assert!(String::from_utf8_lossy(&ver.stdout).contains(env!("CARGO_PKG_VERSION")));
    // Usage and safety-gate problems exit 2.
    let bad = run(home.path(), &["--json", "timecard", "save"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn timecard_show_json_via_cli() {
    let home = TempDir::new();
    let (pid, sid) = targets().paid()[0];
    let d = j(home.path(), &["timecard", "show", &id(sid), "--project", &id(pid)]);
    assert_eq!(d["submission_id"], json!(sid));
    assert!(!arr(&d["days"], "days").is_empty());
}

#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome"]
fn timecard_rates_lists_options() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let res = j(home.path(), &["timecard", "rates", &id(sid), "--project", &id(pid)]);
    let rates = arr(&res["rates"], "rates");
    assert!(!rates.is_empty(), "draft form has no rate");
    for r in rates {
        assert!(!s(&r["id"]).is_empty());
    }
    println!("{} rate(s)", rates.len());
}

/// Mixed week on a multi-rate draft: 2 prep days + 3 shoot days, dry run only.
#[test]
#[ignore = "live: needs the logged-in Wrapbook Chrome and a multi-rate draft"]
fn fill_mixed_rates_dry_run() {
    let home = TempDir::new();
    let (pid, sid) = targets().draft();
    let week_start = pin_draft(home.path());
    let res = j(home.path(), &["timecard", "rates"]);
    let rates = arr(&res["rates"], "rates").clone();
    assert!(rates.len() >= 2, "needs a draft on a deal with more than one rate");
    let (first, second) = (s(&rates[0]["id"]).to_string(), s(&rates[1]["id"]).to_string());
    let before = snapshot(home.path(), pid, sid);
    let dates: Vec<String> = (0..5).map(|i| (week_start + Duration::days(i)).to_string()).collect();
    for (i, d) in dates.iter().enumerate() {
        let rate = if i < 2 { &second } else { &first };
        j(home.path(), &["timecard", "set-day", d, "--start", "8am", "--end", "7pm", "--rate", rate]);
    }
    let res = j(home.path(), &["timecard", "save"]);
    assert_eq!(res["applied"], false);
    let reported = arr(&res["rates"], "rates");
    assert_eq!(reported.len(), 5);
    let fd = form_map(&res);
    let day_only: Vec<&str> = arr(&res["worked_day_only"], "worked_day_only").iter().map(s).collect();
    for (i, d) in dates.iter().enumerate() {
        let want = if i < 2 { &second } else { &first };
        let idx = shift_index(&fd, d);
        assert_eq!(values(&fd, &shift_key(&idx, "rate_id")), [want.as_str()], "rate for day {i}");
        assert_eq!(s(&reported[i]["rate_id"]), want);
        if !day_only.contains(&d.as_str()) {
            assert_eq!(values(&fd, &shift_key(&idx, "detail_attributes][localized_end_at")), ["7:00PM"]);
        }
    }
    // The CLI never saved: the dry run left the draft alone.
    assert_eq!(snapshot(home.path(), pid, sid), before, "dry run changed the draft!");

    // A matcher hitting nothing is an error naming the options.
    j(home.path(), &["timecard", "unstage"]);
    j(home.path(), &["timecard", "set-day", &dates[0], "--start", "8am", "--end", "7pm", "--rate", "zzz-no-such-rate"]);
    let err = try_j(home.path(), &["timecard", "save"]).unwrap_err();
    assert!(err.contains("No rate matches"), "unexpected error: {err}");
}
