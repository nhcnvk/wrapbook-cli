//! The MCP tool catalogue: names, descriptions, JSON schemas and argument validation.
//!
//! Tool names, argument names and descriptions are the contract of the hosted connector (they began as the
//! Python upstream server's), so they stay stable. Each tool turns validated arguments into a [`Plan`]:
//! either CLI command lines for the [`Runner`](super::runner::Runner), or one of the login actions.
//! Building a plan does no I/O, so the whole catalogue is testable offline.

use super::runner::Mode;
use crate::ctx::pyfloat;
use crate::error::{Result, WbError};
use serde_json::{Map, Value, json};

pub type Args = Map<String, Value>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Read,
    Write,
    Login,
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    Steps { mode: Mode, steps: Vec<Vec<String>>, timeout_s: u64 },
    Login,
    LoginStatus,
}

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub kind: Kind,
    pub schema: fn() -> Value,
    pub plan: fn(&Args) -> Result<Plan>,
}

pub const MAX_OUT: usize = 60_000;

pub const INSTRUCTIONS: &str = "The owner's Wrapbook (film/TV crew payroll) account, as a crew member, through their own \
logged-in session on their server. Read tools: projects, timecards (Wrapbook's own computed \
hours, overtime, meal penalties, gross), allowances/kit fees, payments and paystub breakdowns, \
yearly earnings, tax document list, onboarding status, sick leave, notes, contacts, invoices. \
Write tools (fill_timecard, add_kit_fee, add_allowance, add_timecard_note, request_sick_leave, \
submit_timecard) are DRY RUNS by default: show the user the returned form data, and only call \
again with apply/confirm=true after the user explicitly approves. Writes stay refused until the \
owner has verified one real save on the server. Never compute pay yourself; report Wrapbook's \
numbers. Onboarding, profile, bank and tax settings are read-only. Ids come from list_projects \
(project_id) and project_timecards (timecard_id). If a tool reports that the session needs a login, \
call `login`, tell the user to do what it says (log in in the window it opens, or run `wrapbook-cli auth login \
--terminal` on the server; password and MFA are typed by them, never by you), then call `login_status`.";

pub const LOGIN_HINT: &str = "\n[hint] The Wrapbook session on the server needs a login: call the `login` tool, \
have the owner log in (including MFA) in the Wrapbook Chrome window it opens, then call `login_status`. \
On the host the same is `wrapbook-cli auth login` (add `--display :N` for an xrdp/VNC session) or `wrapbook-cli auth login --terminal`.";

// ── validation helpers (the Python server's _id / _date / _text) ──────────

fn bad(msg: impl Into<String>) -> WbError {
    WbError::new("ValueError", msg)
}

pub fn check_id(v: i64, name: &str) -> Result<String> {
    if v <= 0 {
        return Err(bad(format!("{name} must be a positive integer")));
    }
    Ok(v.to_string())
}

pub fn check_date(v: &str) -> Result<String> {
    let b = v.as_bytes();
    let ok = b.len() == 10
        && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    if !ok {
        return Err(bad("dates must be YYYY-MM-DD"));
    }
    Ok(v.to_string())
}

pub fn check_text(v: &str, name: &str, limit: usize) -> Result<String> {
    if v.chars().count() > limit {
        return Err(bad(format!("{name} is too long (max {limit} characters)")));
    }
    Ok(v.to_string())
}

fn int(a: &Args, name: &str, default: Option<i64>) -> Result<i64> {
    match a.get(name) {
        None | Some(Value::Null) => default.ok_or_else(|| bad(format!("{name} is required"))),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| f as i64))
            .ok_or_else(|| bad(format!("{name} must be an integer"))),
        Some(Value::String(s)) => s.trim().parse().map_err(|_| bad(format!("{name} must be an integer"))),
        Some(_) => Err(bad(format!("{name} must be an integer"))),
    }
}

fn float(a: &Args, name: &str, default: Option<f64>) -> Result<f64> {
    match a.get(name) {
        None | Some(Value::Null) => default.ok_or_else(|| bad(format!("{name} is required"))),
        Some(Value::Number(n)) => n.as_f64().ok_or_else(|| bad(format!("{name} must be a number"))),
        Some(Value::String(s)) => s.trim().parse().map_err(|_| bad(format!("{name} must be a number"))),
        Some(_) => Err(bad(format!("{name} must be a number"))),
    }
    .and_then(|f| if f.is_finite() { Ok(f) } else { Err(bad(format!("{name} must be a finite number"))) })
}

fn boolean(a: &Args, name: &str) -> Result<bool> {
    match a.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => Ok(true),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => Err(bad(format!("{name} must be true or false"))),
    }
}

fn string(a: &Args, name: &str, default: &str) -> Result<String> {
    match a.get(name) {
        None | Some(Value::Null) => Ok(default.to_string()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(bad(format!("{name} must be a string"))),
    }
}

fn required_string(a: &Args, name: &str) -> Result<String> {
    match a.get(name) {
        None | Some(Value::Null) => Err(bad(format!("{name} is required"))),
        _ => string(a, name, ""),
    }
}

fn s(v: &str) -> String {
    v.to_string()
}

fn cmd<const N: usize>(parts: [&str; N]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

fn read(steps: Vec<Vec<String>>, timeout_s: u64) -> Result<Plan> {
    Ok(Plan::Steps { mode: Mode::Read, steps, timeout_s })
}

fn write(step: Vec<String>, apply_flag: &str, on: bool) -> Result<Plan> {
    let mut step = step;
    if on {
        step.push(apply_flag.to_string());
    }
    Ok(Plan::Steps { mode: Mode::Write, steps: vec![step], timeout_s: 300 })
}

fn pid(a: &Args) -> Result<String> {
    check_id(int(a, "project_id", None)?, "project_id")
}

fn tid(a: &Args) -> Result<String> {
    check_id(int(a, "timecard_id", None)?, "timecard_id")
}

/// Python-style `str(v)` for the loosely typed values inside `days`.
fn loose(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(x)) => x.clone(),
        Some(other) => other.to_string(),
    }
}

// ── schema helpers ───────────────────────────────────────────────────────

fn schema(props: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let properties: Map<String, Value> = props.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    let mut out = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        out["required"] = json!(required);
    }
    out
}

fn t_int() -> Value {
    json!({"type": "integer"})
}
fn t_int_d(d: i64) -> Value {
    json!({"type": "integer", "default": d})
}
fn t_bool() -> Value {
    json!({"type": "boolean", "default": false})
}
fn t_num() -> Value {
    json!({"type": "number"})
}
fn t_num_d(d: f64) -> Value {
    json!({"type": "number", "default": d})
}
fn t_str() -> Value {
    json!({"type": "string"})
}
fn t_str_d(d: &str) -> Value {
    json!({"type": "string", "default": d})
}

fn none() -> Value {
    schema(vec![], &[])
}
fn project_only() -> Value {
    schema(vec![("project_id", t_int())], &["project_id"])
}
fn project_timecard() -> Value {
    schema(vec![("project_id", t_int()), ("timecard_id", t_int())], &["project_id", "timecard_id"])
}

const ALLOWANCE_KINDS: [&str; 11] = [
    "per-diem", "per-diem-taxable", "mileage", "wardrobe", "wardrobe-cleaning", "car", "cell-phone", "computer",
    "living", "meal", "expense",
];

// ── the catalogue ────────────────────────────────────────────────────────

pub fn all() -> Vec<ToolDef> {
    use Kind::{Login, Read, Write};
    vec![
        // reads
        ToolDef {
            name: "session_status",
            description: "Whether the server's Wrapbook session is logged in. Call first if other tools fail.",
            kind: Read,
            schema: none,
            plan: |_| read(vec![cmd(["auth", "status"])], 60),
        },
        ToolDef {
            name: "list_projects",
            description: "The owner's Wrapbook projects: project_id, name, production company, job title, dates, rate, kit rate.",
            kind: Read,
            schema: || schema(vec![("include_past", t_bool())], &[]),
            plan: |a| {
                let mut c = cmd(["project", "list"]);
                if boolean(a, "include_past")? {
                    c.push(s("--past"));
                }
                read(vec![c], 300)
            },
        },
        ToolDef {
            name: "project_timecards",
            description: "Timecards on one project: timecard_id, week ending, days/hours, gross, status, payments, editable (draft).",
            kind: Read,
            schema: project_only,
            plan: |a| read(vec![vec![s("project"), s("show"), pid(a)?]], 300),
        },
        ToolDef {
            name: "all_timecards",
            description: "Timecard status across every current project (slower: one page per project).",
            kind: Read,
            schema: none,
            plan: |_| read(vec![cmd(["status", "submissions"])], 600),
        },
        ToolDef {
            name: "open_weeks",
            description: "Workweeks on a project that a new timecard can be opened for (start_date, week_ending).",
            kind: Read,
            schema: project_only,
            plan: |a| read(vec![vec![s("week"), s("list"), s("--project"), pid(a)?]], 300),
        },
        ToolDef {
            name: "timecard",
            description: "One timecard as Wrapbook computed it: per-day times, hours, regular/OT wages, meal penalties, allowances, gross, status.",
            kind: Read,
            schema: project_timecard,
            plan: |a| read(vec![vec![s("timecard"), s("show"), tid(a)?, s("--project"), pid(a)?]], 300),
        },
        ToolDef {
            name: "timecard_allowances",
            description: "Allowances and expenses on a timecard with details (kit item lists, mileage, per diem, receipts, status, payment).",
            kind: Read,
            schema: project_timecard,
            plan: |a| read(vec![vec![s("allowance"), s("list"), tid(a)?, s("--project"), pid(a)?]], 300),
        },
        ToolDef {
            name: "allowance_types",
            description: "Allowance/expense kinds this production enabled, read from a DRAFT timecard.",
            kind: Read,
            schema: project_timecard,
            plan: |a| read(vec![vec![s("allowance"), s("types"), tid(a)?, s("--project"), pid(a)?]], 300),
        },
        ToolDef {
            name: "payments",
            description: "Payments issued to the owner, newest first: payment_id, issue date, production entity, project, items, status, net pay.",
            kind: Read,
            schema: || schema(vec![("max_pages", t_int_d(1))], &[]),
            plan: |a| {
                let n = int(a, "max_pages", Some(1))?.clamp(1, 10);
                read(vec![vec![s("status"), s("payments"), s("--max-pages"), n.to_string()]], 300)
            },
        },
        ToolDef {
            name: "paystub",
            description: "Breakdown of one paystub: earnings lines (regular, OT, meal penalty, kit, allowances), taxes, deductions, net. SSN/bank masked.",
            kind: Read,
            schema: || schema(vec![("payment_id", t_int())], &["payment_id"]),
            plan: |a| read(vec![vec![s("earnings"), s("stub"), check_id(int(a, "payment_id", None)?, "payment_id")?]], 300),
        },
        ToolDef {
            name: "earnings_summary",
            description: "Year totals from paystubs by production entity and project: gross, wages, kit/box rentals, taxes, net. Flags entities with >= $2,000 kit rentals (W-9 / 1099-MISC).",
            kind: Read,
            schema: || schema(vec![("year", t_int())], &["year"]),
            plan: |a| {
                let year = int(a, "year", None)?;
                if !(2015..=2100).contains(&year) {
                    return Err(bad("year out of range"));
                }
                read(vec![vec![s("earnings"), s("summary"), s("--year"), year.to_string()]], 900)
            },
        },
        ToolDef {
            name: "tax_documents",
            description: "Tax documents on file (metadata only): W-4/state/W-9 withholding forms and year-end W-2, 1099, EITC notices by year.",
            kind: Read,
            schema: none,
            plan: |_| read(vec![cmd(["tax", "list"])], 300),
        },
        ToolDef {
            name: "onboarding_status",
            description: "Onboarding status: per project onboarding state, I-9, start paperwork signatures still pending, plus account to-dos. project_id 0 = all current projects.",
            kind: Read,
            schema: || schema(vec![("project_id", t_int_d(0))], &[]),
            plan: |a| {
                let p = int(a, "project_id", Some(0))?;
                let mut c = cmd(["onboarding", "status"]);
                if p != 0 {
                    c.extend([s("--project"), check_id(p, "project_id")?]);
                }
                read(vec![c], 600)
            },
        },
        ToolDef {
            name: "project_documents",
            description: "Start paperwork on a project (deal memo, NDA, wage notice...) with your and the company's signature status, and I-9 status.",
            kind: Read,
            schema: project_only,
            plan: |a| read(vec![vec![s("docs"), s("list"), pid(a)?]], 300),
        },
        ToolDef {
            name: "sick_leave",
            description: "Paid sick leave per employer: accrued, available, pending, used hours and request history.",
            kind: Read,
            schema: none,
            plan: |_| read(vec![cmd(["sick-leave", "show"])], 300),
        },
        ToolDef {
            name: "timecard_notes",
            description: "Notes on a timecard (messages between the owner and payroll/production).",
            kind: Read,
            schema: project_timecard,
            plan: |a| read(vec![vec![s("notes"), s("list"), tid(a)?, s("--project"), pid(a)?]], 300),
        },
        ToolDef {
            name: "timecard_rates",
            description: "The rates selectable per day on a DRAFT timecard (id + label). Use a rate's id or a unique part of its label as \"rate\" in fill_timecard.",
            kind: Read,
            schema: project_timecard,
            plan: |a| read(vec![vec![s("timecard"), s("rates"), tid(a)?, s("--project"), pid(a)?]], 300),
        },
        ToolDef {
            name: "project_contacts",
            description: "The production's point of contact (email) for a project.",
            kind: Read,
            schema: project_only,
            plan: |a| read(vec![vec![s("project"), s("contacts"), pid(a)?]], 300),
        },
        ToolDef {
            name: "invoices",
            description: "Contractor invoices (weekly submissions on 'Invoice based payment' deals). project_id 0 = all contractor projects.",
            kind: Read,
            schema: || schema(vec![("project_id", t_int_d(0))], &[]),
            plan: |a| {
                let p = int(a, "project_id", Some(0))?;
                let mut c = cmd(["invoice", "list"]);
                if p != 0 {
                    c.extend([s("--project"), check_id(p, "project_id")?]);
                }
                read(vec![c], 300)
            },
        },
        ToolDef {
            name: "account_overview",
            description: "Account settings overview, masked (SSN/bank last 4, no DOB): payment method, tax-form delivery, loan-out, demographics.",
            kind: Read,
            schema: none,
            plan: |_| read(vec![cmd(["account", "show"])], 300),
        },
        // writes (dry run unless apply/confirm)
        ToolDef {
            name: "fill_timecard",
            description: "Fill days on a DRAFT timecard. days: [{\"date\": \"YYYY-MM-DD\", \"start\": \"7am\", \"end\": \"7:30pm\",\n\"meals\": [\"1pm-1:30pm\"], \"rate\": \"prep\"}] (max 2 meals/day; times like 07:00, 7am, 19:30, 7.5).\nOptional \"rate\" picks the day's rate on multi-rate deals: a rate id or a unique part of its label\n(see timecard_rates); it errors if it matches none or several. Or {\"date\": ..., \"clear\": true}.\nDry run by default: returns exactly what Wrapbook's form would receive. apply=true saves the draft\n(never submits) and only after the user approved the dry run.",
            kind: Write,
            schema: || {
                schema(
                    vec![
                        ("project_id", t_int()),
                        ("timecard_id", t_int()),
                        (
                            "days",
                            json!({"type": "array", "items": {
                                "type": "object",
                                "properties": {
                                    "date": {"type": "string", "description": "YYYY-MM-DD"},
                                    "start": {"type": "string"},
                                    "end": {"type": "string"},
                                    "meals": {"type": "array", "items": {"type": "string"}, "maxItems": 2},
                                    "rate": {"type": "string"},
                                    "clear": {"type": "boolean"}
                                },
                                "required": ["date"]
                            }}),
                        ),
                        ("apply", t_bool()),
                    ],
                    &["project_id", "timecard_id", "days"],
                )
            },
            plan: plan_fill_timecard,
        },
        ToolDef {
            name: "add_kit_fee",
            description: "Add a kit/box fee (kit rental) to a DRAFT timecard: daily_amount x units (days), with the kit item list text.\nDry run by default; apply=true only after the user approved the dry run.",
            kind: Write,
            schema: || {
                schema(
                    vec![
                        ("project_id", t_int()),
                        ("timecard_id", t_int()),
                        ("date", t_str()),
                        ("daily_amount", t_num()),
                        ("units", t_num_d(1.0)),
                        ("kit_items", t_str_d("")),
                        ("apply", t_bool()),
                    ],
                    &["project_id", "timecard_id", "date", "daily_amount"],
                )
            },
            plan: |a| {
                let args = vec![
                    s("kit"), s("add"),
                    s("--date"), check_date(&required_string(a, "date")?)?,
                    s("--daily"), pyfloat(float(a, "daily_amount", None)?),
                    s("--units"), pyfloat(float(a, "units", Some(1.0))?),
                    s("--items"), check_text(&string(a, "kit_items", "")?, "kit_items", 4000)?,
                    s("--project"), pid(a)?,
                    s("--timecard"), tid(a)?,
                ];
                write(args, "--apply", boolean(a, "apply")?)
            },
        },
        ToolDef {
            name: "add_allowance",
            description: "Add an allowance/expense to a DRAFT timecard. amount is per unit (whole amount for 'expense');\nmileage takes miles only (Wrapbook applies the rate). Mileage logs / receipts can't be attached through\nthis connector; the dry run says if Wrapbook requires one. Dry run by default; apply=true only after approval.",
            kind: Write,
            schema: || {
                schema(
                    vec![
                        ("project_id", t_int()),
                        ("timecard_id", t_int()),
                        ("kind", json!({"type": "string", "enum": ALLOWANCE_KINDS})),
                        ("date", t_str()),
                        ("amount", t_num_d(0.0)),
                        ("units", t_num_d(0.0)),
                        ("miles", t_num_d(0.0)),
                        ("notes", t_str_d("")),
                        ("apply", t_bool()),
                    ],
                    &["project_id", "timecard_id", "kind", "date"],
                )
            },
            plan: |a| {
                let kind = required_string(a, "kind")?;
                if !ALLOWANCE_KINDS.contains(&kind.as_str()) {
                    return Err(bad(format!("kind must be one of: {}", ALLOWANCE_KINDS.join(", "))));
                }
                let mut args = vec![
                    s("allowance"), s("add"),
                    s("--kind"), kind,
                    s("--date"), check_date(&required_string(a, "date")?)?,
                    s("--project"), pid(a)?,
                    s("--timecard"), tid(a)?,
                ];
                for (key, flag) in [("amount", "--amount"), ("units", "--units"), ("miles", "--miles")] {
                    let v = float(a, key, Some(0.0))?;
                    if v != 0.0 {
                        args.extend([s(flag), pyfloat(v)]);
                    }
                }
                let notes = string(a, "notes", "")?;
                if !notes.is_empty() {
                    args.extend([s("--notes"), check_text(&notes, "notes", 1000)?]);
                }
                write(args, "--apply", boolean(a, "apply")?)
            },
        },
        ToolDef {
            name: "add_timecard_note",
            description: "Add a note to payroll/production on a timecard. Dry run by default; apply=true only after the user approved the exact text.",
            kind: Write,
            schema: || {
                schema(
                    vec![("project_id", t_int()), ("timecard_id", t_int()), ("text", t_str()), ("apply", t_bool())],
                    &["project_id", "timecard_id", "text"],
                )
            },
            plan: |a| {
                let args = vec![
                    s("notes"), s("add"), check_text(&required_string(a, "text")?, "text", 2000)?,
                    s("--timecard"), tid(a)?,
                    s("--project"), pid(a)?,
                ];
                write(args, "--apply", boolean(a, "apply")?)
            },
        },
        ToolDef {
            name: "request_sick_leave",
            description: "Request paid sick time on a project. Don't put medical details in notes. Dry run by default; apply=true only after approval.",
            kind: Write,
            schema: || {
                schema(
                    vec![
                        ("project_id", t_int()),
                        ("date", t_str()),
                        ("hours", t_num()),
                        ("notes", t_str_d("")),
                        ("apply", t_bool()),
                    ],
                    &["project_id", "date", "hours"],
                )
            },
            plan: |a| {
                let mut args = vec![
                    s("sick-leave"), s("request"),
                    s("--date"), check_date(&required_string(a, "date")?)?,
                    s("--hours"), pyfloat(float(a, "hours", None)?),
                    s("--project"), pid(a)?,
                ];
                let notes = string(a, "notes", "")?;
                if !notes.is_empty() {
                    args.extend([s("--notes"), check_text(&notes, "notes", 500)?]);
                }
                write(args, "--apply", boolean(a, "apply")?)
            },
        },
        ToolDef {
            name: "submit_timecard",
            description: "Submit a saved draft timecard for approval (ticks Wrapbook's attestation). Without confirm it only shows\nwhat would be clicked. confirm=true only when the user explicitly asks to submit after reviewing the timecard.",
            kind: Write,
            schema: || {
                schema(vec![("project_id", t_int()), ("timecard_id", t_int()), ("confirm", t_bool())], &["project_id", "timecard_id"])
            },
            plan: |a| {
                let args = vec![s("timecard"), s("submit"), s("--project"), pid(a)?, tid(a)?];
                write(args, "--confirm", boolean(a, "confirm")?)
            },
        },
        // login (no secrets are ever accepted as arguments)
        ToolDef {
            name: "login_status",
            description: "Whether the Wrapbook browser is running and logged in. After `login`, call this to see if the owner has finished logging in.",
            kind: Login,
            schema: none,
            plan: |_| Ok(Plan::LoginStatus),
        },
        ToolDef {
            name: "login",
            description: "Help the owner log in to Wrapbook. With a display it opens the Wrapbook Chrome login window; otherwise it tells them to run `wrapbook-cli auth login --terminal` on the server. The owner types password and MFA code themselves; never ask for or pass a password or code. Then call login_status.",
            kind: Login,
            schema: none,
            plan: |_| Ok(Plan::Login),
        },
    ]
}

fn plan_fill_timecard(a: &Args) -> Result<Plan> {
    let (p, t) = (pid(a)?, tid(a)?);
    let days = match a.get("days") {
        Some(Value::Array(d)) => d,
        _ => return Err(bad("days must contain 1 to 7 entries")),
    };
    if days.is_empty() || days.len() > 7 {
        return Err(bad("days must contain 1 to 7 entries"));
    }
    let mut steps = Vec::new();
    for d in days {
        let d = d.as_object().ok_or_else(|| bad("each day must be an object"))?;
        let date = check_date(&loose(d.get("date")))?;
        if matches!(d.get("clear"), Some(v) if truthy(v)) {
            steps.push(vec![s("timecard"), s("clear-day"), date]);
            continue;
        }
        let mut step = vec![
            s("timecard"), s("set-day"), date,
            s("--start"), check_text(&loose(d.get("start")), "start", 20)?,
            s("--end"), check_text(&loose(d.get("end")), "end", 20)?,
        ];
        if let Some(Value::Array(meals)) = d.get("meals") {
            for m in meals.iter().take(2) {
                step.extend([s("--meal"), check_text(&loose(Some(m)), "meal", 40)?]);
            }
        }
        if let Some(r) = d.get("rate").filter(|r| truthy(r)) {
            step.extend([s("--rate"), check_text(&loose(Some(r)), "rate", 80)?]);
        }
        steps.push(step);
    }
    let mut save = vec![s("timecard"), s("save")];
    if boolean(a, "apply")? {
        save.push(s("--apply"));
    }
    save.extend([s("--project"), p, t]);
    steps.push(save);
    Ok(Plan::Steps { mode: Mode::Write, steps, timeout_s: 300 })
}

/// Python truthiness for the loosely typed day fields.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(x) => !x.is_empty(),
        Value::Array(x) => !x.is_empty(),
        Value::Object(x) => !x.is_empty(),
    }
}
