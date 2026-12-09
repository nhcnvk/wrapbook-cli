//! Allowances and expenses beyond kit/box fees.
//!
//! Adds `allowance add|list|show|form` to the `allowance` group and
//! `import crewcall-mileage` to the `import` group. Port of commands/allowances_ext.py.
#![allow(clippy::collapsible_if)]

use crate::backend::Wrapbook;
use crate::core::allowances::{self as ax, BuildOpts};
use crate::core::{importers, projects};
use crate::ctx::{Ctx, arg_f64, arg_flag, arg_i64, arg_many, arg_str, cell, fmt_g, money, money_v, pystr, table};
use crate::error::{Result, WbError, wb};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::LazyLock;

fn null() -> &'static Value {
    static N: Value = Value::Null;
    &N
}

fn g<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(null())
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `a or b` on JSON values.
fn or<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
    if truthy(a) { a } else { b }
}

fn chars_prefix(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ── helpers ──────────────────────────────────────────────────────────────

fn csv_field(v: &str) -> String {
    if v.contains([',', '"', '\n']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v.to_string() }
}

/// Trimmed mileage log for the allowance attachment: `Date,Day,From,To,Miles` plus a total row.
/// Takes [`crewcall_mileage`] days; no pay or rate information.
pub fn mileage_log_csv(days: &[Value]) -> String {
    let mut out = String::from("Date,Day,From,To,Miles\n");
    let mut total = 0.0;
    for d in days {
        let (date, label) = (pystr(g(d, "date")), pystr(g(d, "label")));
        let legs = g(d, "legs").as_array().map(Vec::as_slice).unwrap_or_default();
        for l in legs {
            let m = pystr(g(l, "miles")).trim().parse::<f64>().unwrap_or(0.0);
            out.push_str(&format!("{},{},{},{},{}\n", csv_field(&date), csv_field(&label), csv_field(&pystr(g(l, "from"))),
                                  csv_field(&pystr(g(l, "to"))), fmt_g(m)));
        }
        let miles = g(d, "miles").as_f64().unwrap_or(0.0);
        if legs.is_empty() {
            out.push_str(&format!("{},{},,,{}\n", csv_field(&date), csv_field(&label), fmt_g(miles)));
        }
        total += miles;
    }
    out.push_str(&format!("Total,,,,{}\n", fmt_g(crate::html::round2(total))));
    out
}

/// Week start of a draft timecard, checking the kind is enabled on it.
fn draft_context(wbk: &mut Wrapbook, pid: i64, sid: i64, kind: Option<&str>) -> Result<String> {
    let form = projects::timecard_form(wbk, pid, sid)?;
    let week = g(&form, "week_start").as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let Some(week) = week.filter(|_| truthy(g(&form, "editable"))) else {
        return Err(wb("Timecard is not an editable draft; allowances can only be added to drafts"));
    };
    if let Some(kind) = kind {
        let spec = ax::spec(kind).unwrap();
        let mut enabled: BTreeSet<&'static str> = BTreeSet::new();
        for t in g(&form, "allowance_types").as_array().map(Vec::as_slice).unwrap_or_default() {
            let q = ax::query_of(g(t, "url").as_str().unwrap_or(""));
            if let Ok(k) = ax::kind_from_route(g(t, "kind").as_str().unwrap_or(""), &q) {
                enabled.insert(k);
            }
        }
        if !enabled.contains(kind) {
            return Err(wb(format!(
                "{} is not enabled on this project. Enabled: {}",
                spec.label,
                enabled.into_iter().collect::<Vec<_>>().join(", ")
            )));
        }
    }
    Ok(week)
}

/// `click.Path(exists=True, dir_okay=False)`.
fn check_file(opt: &str, p: &str) -> Result<()> {
    let path = std::path::Path::new(p);
    if !path.exists() {
        return Err(WbError::usage(format!("Invalid value for '{opt}': File '{p}' does not exist.")));
    }
    if path.is_dir() {
        return Err(WbError::usage(format!("Invalid value for '{opt}': File '{p}' is a directory.")));
    }
    Ok(())
}

/// Python `csv.reader` (excel dialect) over a string: blank lines give empty rows.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    #[derive(Clone, Copy, PartialEq)]
    enum S {
        StartRecord,
        StartField,
        InField,
        InQuoted,
        QuoteInQuoted,
    }
    let chars: Vec<char> = text.chars().collect();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut st = S::StartRecord;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let nl = c == '\n' || c == '\r';
        if nl && c == '\r' && chars.get(i + 1) == Some(&'\n') && st != S::InQuoted {
            i += 1; // CRLF is one terminator
        }
        match st {
            S::StartRecord => {
                if nl {
                    rows.push(Vec::new());
                } else {
                    st = S::StartField;
                    continue;
                }
            }
            S::StartField => {
                if c == '"' {
                    st = S::InQuoted;
                } else if c == ',' {
                    row.push(std::mem::take(&mut field));
                } else if nl {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    st = S::StartRecord;
                } else {
                    field.push(c);
                    st = S::InField;
                }
            }
            S::InField => {
                if c == ',' {
                    row.push(std::mem::take(&mut field));
                    st = S::StartField;
                } else if nl {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    st = S::StartRecord;
                } else {
                    field.push(c);
                }
            }
            S::InQuoted => {
                if c == '"' {
                    st = S::QuoteInQuoted;
                } else {
                    field.push(c);
                }
            }
            S::QuoteInQuoted => {
                if c == '"' {
                    field.push('"');
                    st = S::InQuoted;
                } else if c == ',' {
                    row.push(std::mem::take(&mut field));
                    st = S::StartField;
                } else if nl {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                    st = S::StartRecord;
                } else {
                    field.push(c);
                    st = S::InField;
                }
            }
        }
        i += 1;
    }
    if st != S::StartRecord {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// Crew Call report -> [{date, label, miles, rate_per_mile, legs}] for days with chargeable mileage.
pub fn crewcall_mileage(text: &str) -> Result<Vec<Value>> {
    static DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z][A-Z ]*DAY \d+$").unwrap());
    let report = importers::parse_crewcall_report(text)?;
    let rows = csv_rows(text);
    struct Block {
        rate: Option<f64>,
        legs: Vec<Value>,
    }
    let mut blocks: Vec<Block> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if r.first().is_some_and(|c| DAY.is_match(c.trim())) && r.iter().any(|c| c == "CALL") {
            blocks.push(Block { rate: None, legs: Vec::new() });
        } else if !blocks.is_empty() && r.first().map(String::as_str) == Some("CHARGEABLE MILEAGE") {
            let cur = blocks.last_mut().unwrap();
            if let Some(rate) = r.get(3).and_then(|s| s.trim().parse::<f64>().ok()) {
                cur.rate = Some(rate);
            }
            let mut j = i + 2;
            while j < rows.len() && !rows[j].is_empty() && rows[j][0] != "TOTAL:" {
                if rows[j].len() >= 3 {
                    cur.legs.push(json!({"from": rows[j][0], "to": rows[j][1], "miles": rows[j][2]}));
                }
                j += 1;
            }
        }
    }
    let mut out = Vec::new();
    let days = g(&report, "days").as_array().map(Vec::as_slice).unwrap_or_default();
    for (d, b) in days.iter().zip(blocks.iter()) {
        if truthy(g(d, "mileage_miles")) {
            out.push(json!({"date": g(d, "date"), "label": g(d, "label"), "miles": g(d, "mileage_miles"),
                            "rate_per_mile": b.rate, "legs": b.legs}));
        }
    }
    Ok(out)
}

// ── clap ─────────────────────────────────────────────────────────────────

fn project_arg() -> Arg {
    Arg::new("project_id").long("project").value_parser(value_parser!(i64))
}

fn timecard_opt() -> Arg {
    Arg::new("submission_id").long("timecard").value_parser(value_parser!(i64))
}

pub fn commands() -> Vec<(&'static str, Command)> {
    let kind_help = format!("Allowance kind: {}", ax::kind_names());
    vec![
        (
            "allowance",
            Command::new("add")
                .about("Add an allowance or expense to a draft timecard. Dry run unless --apply.")
                .allow_negative_numbers(true)
                .arg(Arg::new("kind").long("kind").required(true).help(kind_help.clone()))
                .arg(Arg::new("date").long("date").required(true)
                    .help("Date of expense, YYYY-MM-DD (inside the timecard's week)"))
                .arg(Arg::new("amount").long("amount").value_parser(value_parser!(f64))
                    .help("Amount per unit (the whole amount for 'expense')"))
                .arg(Arg::new("units").long("units").visible_alias("days").value_parser(value_parser!(f64))
                    .help("Units, usually days (default 1)"))
                .arg(Arg::new("rate").long("rate").value_parser(value_parser!(f64))
                    .help("Alias of --amount (per-unit rate)"))
                .arg(Arg::new("miles").long("miles").value_parser(value_parser!(f64))
                    .help("Mileage: number of miles (Wrapbook applies its rate)"))
                .arg(Arg::new("notes").long("notes").visible_alias("description").help("Notes for the production"))
                .arg(Arg::new("location").long("location")
                    .help("Work location id or text (default: Wrapbook's preselected one)"))
                .arg(Arg::new("files").long("file").action(ArgAction::Append).value_name("PATH")
                    .help("Receipt / mileage log / attachment (repeatable)"))
                .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Save the allowance in Wrapbook"))
                .arg(project_arg())
                .arg(timecard_opt()),
        ),
        (
            "allowance",
            Command::new("list")
                .about("All allowances/expenses on a timecard, with details from each one's view.")
                .arg(project_arg())
                .arg(Arg::new("submission_id").value_name("SUBMISSION_ID").value_parser(value_parser!(i64))),
        ),
        (
            "allowance",
            Command::new("show")
                .about("One allowance/expense as Wrapbook shows it (KIND e.g. mileage, expense, per-diem).")
                .arg(Arg::new("kind").value_name("KIND").required(true))
                .arg(Arg::new("allowance_id").value_name("ALLOWANCE_ID").required(true).value_parser(value_parser!(i64)))
                .arg(project_arg()),
        ),
        (
            "allowance",
            Command::new("form")
                .about("Show the fields Wrapbook's new-allowance form asks for (read only).")
                .arg(Arg::new("kind").long("kind").required(true).help(kind_help))
                .arg(Arg::new("date").long("date").help("Date (default: last day of the week)"))
                .arg(project_arg())
                .arg(timecard_opt()),
        ),
        (
            "import",
            Command::new("crewcall-mileage")
                .about("Turn Crew Call CHARGEABLE MILEAGE into mileage allowances (preview, --check dry runs, or --apply).")
                .arg(Arg::new("report_csv").value_name("REPORT_CSV").required(true))
                .arg(Arg::new("check").long("check").action(ArgAction::SetTrue)
                    .help("Dry-run each in-week day through Wrapbook's mileage form"))
                .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue)
                    .help("Add one mileage allowance per in-week day (dry-runs every day first)"))
                .arg(Arg::new("files").long("file").action(ArgAction::Append).value_name("PATH")
                    .help("Mileage log to attach instead of the generated one (repeatable)"))
                .arg(project_arg())
                .arg(timecard_opt()),
        ),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("allowance", "add") => allowance_add(ctx, m),
        ("allowance", "list") => allowance_list(ctx, m),
        ("allowance", "show") => allowance_show(ctx, m),
        ("allowance", "form") => allowance_form(ctx, m),
        ("import", "crewcall-mileage") => import_crewcall_mileage(ctx, m),
        _ => return None,
    })
}

// ── commands ─────────────────────────────────────────────────────────────

fn allowance_add(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let files = arg_many(m, "files");
    for f in &files {
        check_file("--file", f)?;
    }
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let (amount, rate) = (arg_f64(m, "amount"), arg_f64(m, "rate"));
    if let (Some(r), Some(a)) = (rate, amount) {
        if r != a {
            return Err(ax::aerr("give --amount or --rate, not both"));
        }
    }
    let date = arg_str(m, "date").unwrap_or("");
    let k = ax::resolve_kind(arg_str(m, "kind").unwrap_or(""))?;
    let week = if ctx.session.get_i64("submission_id") == Some(sid) {
        ctx.session.get_str("week_start").map(str::to_string)
    } else {
        None
    };
    let v = ax::build_allowance(
        k,
        date,
        &BuildOpts {
            units: arg_f64(m, "units"),
            amount: amount.or(rate),
            miles: arg_f64(m, "miles"),
            notes: arg_str(m, "notes"),
            files: &files,
            location: arg_str(m, "location"),
            week_start: week.as_deref(),
            allow_missing_files: false,
        },
    )?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes(&format!("Adding a {}", ax::spec(k).unwrap().label.to_lowercase()), false)?;
    }
    let wbk = ctx.wb()?;
    let week_start = draft_context(wbk, pid, sid, Some(k))?;
    let in_week = ax::iso_date(date)?.signed_duration_since(ax::iso_date(&week_start)?).num_days();
    if !(0..=6).contains(&in_week) {
        return Err(ax::aerr(format!("{date} is outside this timecard's week (starts {week_start})")));
    }
    let mut res = ax::fill_allowance(wbk, pid, sid, &week_start, k, &v, None, apply)?;
    res["allowance"] = v.clone();
    ctx.emit(&res, |r| {
        let what = if truthy(g(&v, "miles")) {
            format!(
                "{} miles (Wrapbook total {})",
                fmt_g(g(&v, "miles").as_f64().unwrap_or(0.0)),
                money_v(g(r, "mileage_amount"))
            )
        } else {
            format!(
                "{} \u{d7} {} = {}",
                fmt_g(g(&v, "units").as_f64().unwrap_or(0.0)),
                money_v(g(&v, "unit_amount")),
                money_v(g(&v, "total"))
            )
        };
        let nfiles = g(&v, "files").as_array().map(Vec::len).unwrap_or(0);
        let att = if nfiles > 0 { format!(" with {nfiles} attachment(s)") } else { String::new() };
        let label = pystr(g(&v, "label"));
        let date = pystr(g(&v, "date"));
        if g(r, "applied") == &json!(true) {
            println!("Saved {label} {what} on {date}.");
        } else {
            println!("Dry run: {label} {what} on {date}{att}. Add --apply to save.");
        }
        for w in g(&v, "warnings").as_array().map(Vec::as_slice).unwrap_or_default() {
            println!("- {}", pystr(w));
        }
    });
    Ok(())
}

fn allowance_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let data = ax::list_on_timecard(ctx.wb()?, pid, sid)?;
    ctx.emit(&data, |d| {
        let items = d.as_array().map(Vec::as_slice).unwrap_or_default();
        if items.is_empty() {
            println!("No allowances on this timecard.");
            return;
        }
        let rows = items
            .iter()
            .map(|a| {
                let row = g(a, "row");
                let units_or_miles = if truthy(g(a, "miles")) {
                    format!("{} mi", fmt_g(g(a, "miles").as_f64().unwrap_or(0.0)))
                } else {
                    cell(g(row, "units"))
                };
                let notes = pystr(or(or(g(a, "notes"), g(a, "items")), &json!("")));
                vec![
                    cell(g(a, "allowance_id")),
                    cell(or(g(a, "date"), g(row, "date"))),
                    cell(g(a, "type")),
                    units_or_miles,
                    money_v(g(a, "amount")),
                    money_v(g(a, "total")),
                    cell(or(g(a, "status"), g(row, "status"))),
                    cell(g(a, "payment")),
                    chars_prefix(&notes, 40),
                ]
            })
            .collect();
        table(&["ID", "Date", "Type", "Units", "Amount", "Total", "Status", "Payment", "Notes"], rows);
    });
    Ok(())
}

fn allowance_show(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let k = ax::resolve_kind(arg_str(m, "kind").unwrap_or(""))?;
    let aid = arg_i64(m, "allowance_id").unwrap_or(0);
    let data = ax::show(ctx.wb()?, pid, k, aid)?;
    ctx.emit(&data, |d| {
        println!(
            "{} #{}  {}  total {}",
            pystr(g(d, "type")),
            pystr(g(d, "allowance_id")),
            pystr(g(d, "date")),
            money_v(g(d, "total"))
        );
        if let Some(Value::Object(f)) = d.get("fields") {
            for (label, value) in f {
                println!("  {label}: {}", pystr(value));
            }
        }
        if truthy(g(d, "edit_url")) {
            println!("  (editable: {})", pystr(g(d, "edit_url")));
        }
    });
    Ok(())
}

fn allowance_form(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let k = ax::resolve_kind(arg_str(m, "kind").unwrap_or(""))?;
    let wbk = ctx.wb()?;
    let week_start = draft_context(wbk, pid, sid, Some(k))?;
    let d = match arg_str(m, "date").filter(|s| !s.is_empty()) {
        Some(d) => d.to_string(),
        None => (ax::iso_date(&week_start)? + chrono::Duration::days(6)).format("%Y-%m-%d").to_string(),
    };
    let data = ax::new_form(wbk, pid, sid, &week_start, k, &d)?;
    ctx.emit(&data, |d| {
        if g(d, "found") != &json!(true) {
            println!("Allowance form not found.");
            return;
        }
        println!(
            "{}  ->  {} {}   (dates {}..{})",
            pystr(g(d, "title")),
            pystr(g(d, "method")),
            pystr(g(d, "action")),
            pystr(g(d, "date_min")),
            pystr(g(d, "date_max"))
        );
        if truthy(g(d, "banner")) {
            println!("  {}", pystr(g(d, "banner")));
        }
        let rows = g(d, "fields")
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|f| {
                vec![
                    cell(g(f, "key")),
                    if truthy(g(f, "label")) { cell(g(f, "label")) } else { format!("({})", pystr(g(f, "type"))) },
                    if truthy(g(f, "required")) { "yes".into() } else { String::new() },
                    if truthy(g(f, "disabled")) { "(computed)".into() } else { cell(g(f, "value")) },
                ]
            })
            .collect();
        table(&["Field", "Label", "Req", "Value"], rows);
        let a = g(d, "attachments");
        if truthy(a) {
            println!(
                "  Attachments: {}{}",
                pystr(g(a, "label")),
                if truthy(g(a, "required")) { " (required)" } else { "" }
            );
        }
    });
    Ok(())
}

fn import_crewcall_mileage(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let report = arg_str(m, "report_csv").unwrap_or("");
    check_file("'REPORT_CSV'", report)?;
    let user_files = arg_many(m, "files");
    for f in &user_files {
        check_file("--file", f)?;
    }
    let raw = std::fs::read(report)?;
    let text = String::from_utf8(raw).map_err(|e| WbError::new("UnicodeDecodeError", e.to_string()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).replace("\r\n", "\n").replace('\r', "\n");
    let mut days = crewcall_mileage(&text)?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Adding mileage allowances", false)?;
    }
    let live = apply || arg_flag(m, "check");
    let mut data = Map::new();
    data.insert("checked".into(), json!([]));
    data.insert("skipped".into(), json!([]));
    data.insert("applied".into(), json!([]));
    let mut ctx_week: Option<(i64, i64, String)> = None;
    let mut skipped = Vec::new();
    if live {
        let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
        let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
        let week_start = draft_context(ctx.wb()?, pid, sid, Some("mileage"))?;
        let ws = ax::iso_date(&week_start)?;
        let mut keep = Vec::new();
        for d in days {
            let date = g(&d, "date").as_str().unwrap_or("").to_string();
            let diff = ax::iso_date(&date)?.signed_duration_since(ws).num_days();
            if (0..=6).contains(&diff) {
                keep.push(d);
            } else {
                skipped.push(json!({"date": date, "reason": format!("outside week starting {week_start}")}));
            }
        }
        days = keep;
        data.insert("week_start".into(), json!(week_start));
        ctx_week = Some((pid, sid, week_start));
    }
    // The generated log (in-week days only) is attached unless --file overrides it.
    let mut log_dir: Option<std::path::PathBuf> = None;
    let mut files = user_files.clone();
    if live && files.is_empty() && !days.is_empty() {
        let dir = std::env::temp_dir().join(format!("wrapbook-cli-mileage-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let log = dir.join("mileage-log.csv");
        let csv = mileage_log_csv(&days);
        std::fs::write(&log, &csv)?;
        data.insert("generated_log".into(), json!(csv));
        files = vec![log.to_string_lossy().to_string()];
        log_dir = Some(dir);
    }
    let mut entries: Vec<Value> = Vec::new();
    for d in &days {
        let mut e = ax::build_allowance(
            "mileage",
            g(d, "date").as_str().unwrap_or(""),
            &BuildOpts { miles: g(d, "miles").as_f64(), files: &files, allow_missing_files: true, ..Default::default() },
        )?;
        e["source"] = d.clone();
        entries.push(e);
    }
    data.insert("entries".into(), Value::Array(entries.clone()));
    let run = (|| -> Result<()> {
        let Some((pid, sid, week_start)) = ctx_week.clone() else { return Ok(()) };
        let wbk = ctx.wb()?;
        // Dry run every day first, so a bad day stops the batch before anything is saved.
        let mut checked = Vec::new();
        for e in &entries {
            let r = ax::fill_allowance(wbk, pid, sid, &week_start, "mileage", e, None, false)?;
            checked.push(json!({"date": g(e, "date"), "miles": g(e, "miles"), "wrapbook_total": g(&r, "mileage_amount"),
                                "wrapbook_rate": g(&r, "mileage_rate"), "form_data": g(&r, "form_data")}));
        }
        data.insert("checked".into(), Value::Array(checked));
        if apply {
            let mut done = Vec::new();
            for e in &entries {
                match ax::fill_allowance(wbk, pid, sid, &week_start, "mileage", e, None, true) {
                    Ok(r) => done.push(json!({"date": g(e, "date"), "miles": g(e, "miles"), "wrapbook_total": g(&r, "mileage_amount")})),
                    Err(err) => {
                        let saved: Vec<String> = done.iter().map(|d| pystr(g(d, "date"))).collect();
                        return Err(wb(format!(
                            "Saved {} of {} mileage allowance(s) [{}]; stopped at {}: {}",
                            done.len(), entries.len(), saved.join(", "), pystr(g(e, "date")), err.message
                        )));
                    }
                }
            }
            data.insert("applied".into(), Value::Array(done));
        }
        Ok(())
    })();
    if let Some(dir) = log_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
    run?;
    data.insert("skipped".into(), Value::Array(skipped));
    let data = Value::Object(data);
    ctx.emit(&data, |r| {
        let entries = g(r, "entries").as_array().map(Vec::as_slice).unwrap_or_default();
        if entries.is_empty() {
            println!("No chargeable mileage in this report{}.", if live { " for this week" } else { "" });
        }
        let rows = entries
            .iter()
            .map(|e| {
                let src = g(e, "source");
                let rate = g(src, "rate_per_mile");
                let miles = g(e, "miles").as_f64().unwrap_or(0.0);
                vec![
                    cell(g(e, "date")),
                    cell(g(src, "label")),
                    fmt_g(miles),
                    cell(rate),
                    if truthy(rate) {
                        money(Some(crate::html::round2(miles * rate.as_f64().unwrap_or(0.0))))
                    } else {
                        "-".into()
                    },
                ]
            })
            .collect();
        table(&["Date", "Day", "Miles", "Crew Call rate", "Crew Call amount"], rows);
        for c in g(r, "checked").as_array().map(Vec::as_slice).unwrap_or_default() {
            println!(
                "Dry run {}: Wrapbook would pay {} at ${}/mile.",
                pystr(g(c, "date")),
                money_v(g(c, "wrapbook_total")),
                pystr(g(c, "wrapbook_rate"))
            );
        }
        for a in g(r, "applied").as_array().map(Vec::as_slice).unwrap_or_default() {
            println!("Saved {} mi on {} (Wrapbook total {}).", fmt_g(g(a, "miles").as_f64().unwrap_or(0.0)),
                     pystr(g(a, "date")), money_v(g(a, "wrapbook_total")));
        }
        for s in g(r, "skipped").as_array().map(Vec::as_slice).unwrap_or_default() {
            println!("Skipped {}: {}.", pystr(g(s, "date")), pystr(g(s, "reason")));
        }
        if !apply {
            if !live && entries.iter().any(|e| truthy(g(e, "warnings"))) {
                println!("- Wrapbook requires a mileage log; --check/--apply attach a generated one (or pass --file).");
            }
            println!("Add --apply to add these as mileage allowances (a trimmed log CSV is attached).");
        }
    });
    Ok(())
}
