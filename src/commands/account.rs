//! Account settings (read-only), paid sick leave, timecard notes and project contacts.
//! Port of wrapbook_cli/commands/account.py.
//!
//! Groups: `account`, `sick-leave`, `notes`, and `project contacts` on the existing project group.
//! Profile, tax, bank and notification settings are never changed here. Sick time requests and
//! notes are dry runs unless --apply, and --apply is gated by require_writes() and the global --dry-run.

use crate::core::account as acct;
use crate::core::account::pyrepr_str;
use crate::ctx::{Ctx, arg_f64, arg_flag, arg_i64, arg_str, cell, fmt_g, pystr, table};
use crate::error::Result;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::Value;

fn project_opt() -> Arg {
    Arg::new("project").long("project").value_parser(value_parser!(i64))
}

fn hrs(v: &Value) -> String {
    match v.as_f64() {
        None => "-".into(),
        Some(x) => format!("{} h", fmt_g(x)),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "account",
            Command::new("show")
                .about("Profile, payment method, tax delivery and login settings. SSN/bank show last 4 only; no DOB."),
        ),
        (
            "account",
            Command::new("notifications")
                .about("Email notification settings (read-only; change them in Wrapbook at /user/subscriptions)."),
        ),
        (
            "account",
            Command::new("support-files").about("Files shared with Wrapbook Support: file requests and shared files."),
        ),
        (
            "sick-leave",
            Command::new("show")
                .about("Accrued/available/pending/used hours per employer, eligible projects and past requests.")
                .arg(Arg::new("company").long("company").help("Filter by employer name (substring)"))
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .help("Also list employers with no balance and no eligible project"),
                ),
        ),
        (
            "sick-leave",
            Command::new("request")
                .about("Request paid sick time on a project. Dry run unless --apply.")
                .arg(Arg::new("date").long("date").required(true).help("Sick day, YYYY-MM-DD"))
                .arg(
                    Arg::new("hours")
                        .long("hours")
                        .required(true)
                        .value_parser(value_parser!(f64))
                        .allow_negative_numbers(true)
                        .help("Hours for that day"),
                )
                .arg(Arg::new("notes").long("notes").default_value("").help("Optional note (no medical details)"))
                .arg(
                    Arg::new("location")
                        .long("location")
                        .help("Work location id (default: Wrapbook's first)"),
                )
                .arg(project_opt())
                .arg(
                    Arg::new("apply")
                        .long("apply")
                        .action(ArgAction::SetTrue)
                        .help("Submit the sick time request in Wrapbook"),
                ),
        ),
        (
            "notes",
            Command::new("list")
                .about("Notes on a timecard, and whether you can still add one.")
                .arg(Arg::new("submission_id").value_parser(value_parser!(i64)))
                .arg(project_opt()),
        ),
        (
            "notes",
            Command::new("add")
                .about("Add a note to a timecard. Dry run unless --apply.")
                .arg(Arg::new("text").required(true))
                .arg(Arg::new("timecard").long("timecard").value_parser(value_parser!(i64)))
                .arg(project_opt())
                .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Post the note in Wrapbook")),
        ),
        (
            "project",
            Command::new("contacts")
                .about("Production point of contact, and how to request adding an agent.")
                .arg(Arg::new("project_id").value_parser(value_parser!(i64))),
        ),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("account", "show") => account_show(ctx),
        ("account", "notifications") => account_notifications(ctx),
        ("account", "support-files") => account_support_files(ctx),
        ("sick-leave", "show") => sick_leave_show(ctx, m),
        ("sick-leave", "request") => sick_leave_request(ctx, m),
        ("notes", "list") => notes_list(ctx, m),
        ("notes", "add") => notes_add(ctx, m),
        ("project", "contacts") => project_contacts(ctx, m),
        _ => return None,
    })
}

fn account_show(ctx: &mut Ctx) -> Result<()> {
    let data = acct::account_profile(ctx.wb()?)?;
    ctx.emit(&data, |d| {
        let (w, u) = (&d["worker"], &d["user"]);
        println!("{}  ·  {}", pystr(&w["name"]), pystr(&w["email"]));
        let ssn = w["ssn"].as_str().filter(|s| !s.is_empty()).unwrap_or("not on file");
        let phone = match w["phone_last4"].as_str().filter(|s| !s.is_empty()) {
            Some(p) => format!("…{p}"),
            None => "-".into(),
        };
        let address = if truthy(&w["address_on_file"]) {
            format!("on file ({})", w["address_state"].as_str().filter(|s| !s.is_empty()).unwrap_or("?"))
        } else {
            "missing".into()
        };
        let dob = if truthy(&w["dob_on_file"]) { "on file" } else { "missing" };
        println!("SSN {ssn}  ·  phone {phone}  ·  address {address}  ·  DOB {dob}");
        let items: Vec<Vec<String>> = d["items"]
            .as_object()
            .map(|o| o.iter().map(|(k, v)| vec![k.clone(), cell(v)]).collect())
            .unwrap_or_default();
        table(&["Item", "Status"], items);
        println!();
        let emails = arr(&u["emails"])
            .iter()
            .map(|e| format!("{}{}", pystr(&e["email"]), if truthy(&e["primary"]) { " (primary)" } else { "" }))
            .collect::<Vec<_>>()
            .join(", ");
        println!("Login emails: {}", if emails.is_empty() { "-".to_string() } else { emails });
        if let Some(sig) = u["saved_signature"].as_str().filter(|s| !s.is_empty()) {
            println!("Signature: {sig}");
        }
        let links = d["links"]
            .as_object()
            .map(|o| o.iter().map(|(k, v)| format!("{k} {}", pystr(v))).collect::<Vec<_>>().join(", "))
            .unwrap_or_default();
        println!("Edit in Wrapbook: {links}");
    });
    Ok(())
}

fn account_notifications(ctx: &mut Ctx) -> Result<()> {
    let data = acct::notification_settings(ctx.wb()?)?;
    ctx.emit(&data, |d| {
        table(
            &["Group", "Notification", "On"],
            arr(d)
                .iter()
                .map(|n| vec![cell(&n["group"]), cell(&n["label"]), if truthy(&n["enabled"]) { "yes" } else { "no" }.into()])
                .collect(),
        )
    });
    Ok(())
}

fn account_support_files(ctx: &mut Ctx) -> Result<()> {
    let data = acct::support_files(ctx.wb()?)?;
    ctx.emit(&data, |d| {
        for tab in d.as_object().map(|o| o.values().collect::<Vec<_>>()).unwrap_or_default() {
            println!("{}:", pystr(&tab["label"]));
            if !arr(&tab["items"]).is_empty() {
                for it in arr(&tab["items"]) {
                    let vals: Vec<String> = it.as_object().map(|o| o.values().map(pystr).collect()).unwrap_or_default();
                    println!("  {}", vals.join("  "));
                }
            } else {
                println!("  {}", tab["empty_message"].as_str().filter(|s| !s.is_empty()).unwrap_or("none"));
            }
        }
    });
    Ok(())
}

fn sick_leave_show(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let company = arg_str(m, "company").map(str::to_string);
    let show_all = arg_flag(m, "all");
    let data = acct::sick_leave(ctx.wb()?, company.as_deref())?;
    ctx.emit(&data, |d| {
        let has_company = company.as_deref().is_some_and(|c| !c.is_empty());
        let rows: Vec<&Value> = arr(&d["companies"])
            .iter()
            .filter(|c| {
                show_all
                    || has_company
                    || !arr(&c["projects"]).is_empty()
                    || ["accrued_ytd", "total_available", "pending", "used_ytd"].iter().any(|k| truthy(&c[*k]))
            })
            .collect();
        if rows.is_empty() {
            println!("No paid sick leave balances.");
        }
        table(
            &["Employer", "Accrued YTD", "Available", "Pending", "Used YTD"],
            rows.iter()
                .map(|c| {
                    vec![cell(&c["company"]), hrs(&c["accrued_ytd"]), hrs(&c["total_available"]), hrs(&c["pending"]), hrs(&c["used_ytd"])]
                })
                .collect(),
        );
        for c in &rows {
            for p in arr(&c["projects"]) {
                let status = p["status"].as_str().filter(|s| !s.is_empty()).map(|s| format!(" ({s})")).unwrap_or_default();
                let pid = if truthy(&p["project_id"]) { format!("  project {}", pystr(&p["project_id"])) } else { String::new() };
                println!(
                    "\n{} / {}{status}{pid}  used {}, pending {}",
                    pystr(&c["company"]),
                    pystr(&p["project"]),
                    hrs(&p["used_to_date"]),
                    hrs(&p["pending"])
                );
                if let Some(note) = p["request_note"].as_str().filter(|s| !s.is_empty()) {
                    println!("  ! {note}");
                }
                if !arr(&p["history"]).is_empty() {
                    table(
                        &["Date", "Rate", "Hours/day", "Status"],
                        arr(&p["history"])
                            .iter()
                            .map(|x| vec![cell(&x["date"]), cell(&x["rate"]), hrs(&x["hours"]), cell(&x["status"])])
                            .collect(),
                    );
                } else {
                    println!("  No sick time requests.");
                }
            }
        }
        let hidden = arr(&d["companies"]).len() - rows.len();
        if hidden > 0 {
            println!("\n({hidden} employers with 0 h and no eligible project hidden; --all shows them)");
        }
        if !arr(&d["inactive_companies"]).is_empty() && show_all {
            println!("\nInactive companies");
            table(
                &["Employer", "Accrued", "Used"],
                arr(&d["inactive_companies"])
                    .iter()
                    .map(|c| vec![cell(&c["company"]), hrs(&c["total_accrued"]), hrs(&c["used"])])
                    .collect(),
            );
        }
    });
    Ok(())
}

fn sick_leave_request(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let date = arg_str(m, "date").unwrap_or("").to_string();
    let hours = arg_f64(m, "hours").unwrap_or(0.0);
    let notes = arg_str(m, "notes").unwrap_or("").to_string();
    let location = arg_str(m, "location").map(str::to_string);
    let pid = ctx.project_arg(arg_i64(m, "project"))?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Submitting a sick time request", false)?;
    }
    let res = acct::sick_leave_request(ctx.wb()?, pid, &date, hours, &notes, location.as_deref(), apply)?;
    ctx.emit(&res, |r| {
        if truthy(&r["applied"]) {
            println!(
                "Submitted {} h of sick time on {date} (HTTP {}).",
                fmt_g(hours),
                pystr(&r["response_status"])
            );
            return;
        }
        let a = |i: usize| r["allowed_dates"][i].as_str().filter(|s| !s.is_empty()).unwrap_or("?").to_string();
        println!(
            "Dry run: {} h sick time on {} for project {pid} (available {}, allowed dates {} to {}).",
            fmt_g(hours),
            pystr(&r["date_value"]),
            hrs(&r["available_hours"]),
            a(0),
            a(1)
        );
        for p in arr(&r["problems"]) {
            println!("! {}", pystr(p));
        }
        table(
            &["Field", "Value"],
            arr(&r["form_data"]).iter().map(|f| vec![cell(&f[0]), cell(&f[1])]).collect(),
        );
        println!("Add --apply to submit.");
    });
    Ok(())
}

fn notes_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let data = acct::timecard_notes(ctx.wb()?, pid, sid)?;
    ctx.emit(&data, |d| {
        if !arr(&d["notes"]).is_empty() {
            for n in arr(&d["notes"]) {
                let when = n["time"].as_str().unwrap_or("");
                let author = n["author"].as_str().unwrap_or("");
                println!("{}", format!("{when}  {author}").trim());
                println!("  {}", n["body"].as_str().unwrap_or("").replace('\n', "\n  "));
            }
        } else {
            println!("No notes on this timecard.");
        }
        if truthy(&d["can_add"]) {
            println!("You can add a note (`notes add`).");
        } else {
            println!(
                "Read-only: {}",
                d["read_only_reason"].as_str().filter(|s| !s.is_empty()).unwrap_or("notes cannot be added")
            );
        }
    });
    Ok(())
}

fn notes_add(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let text = arg_str(m, "text").unwrap_or("").to_string();
    let pid = ctx.project_arg(arg_i64(m, "project"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "timecard"))?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Adding a timecard note", false)?;
    }
    let res = acct::add_note(ctx.wb()?, pid, sid, &text, apply)?;
    ctx.emit(&res, |r| {
        if truthy(&r["applied"]) {
            println!("Posted note on timecard {sid} (HTTP {}).", pystr(&r["response_status"]));
        } else {
            let body = arr(&r["form_data"])
                .iter()
                .rev()
                .find(|f| f[0] == "payables_note[body]")
                .map(|f| match f[1].as_str() {
                    Some(s) => pyrepr_str(s),
                    None => pystr(&f[1]),
                })
                .unwrap_or_else(|| "None".into());
            println!("Dry run: would post to {}: {body}. Add --apply to post.", pystr(&r["action"]));
        }
    });
    Ok(())
}

fn project_contacts(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let data = acct::project_contacts(ctx.wb()?, pid)?;
    ctx.emit(&data, |d| {
        if !arr(&d["contacts"]).is_empty() {
            table(
                &["Contact", "Email"],
                arr(&d["contacts"]).iter().map(|c| vec![cell(&c["role"]), cell(&c["email"])]).collect(),
            );
        } else {
            println!("No project contact listed.");
        }
        if let Some(url) = d["agent_request_url"].as_str().filter(|s| !s.is_empty()) {
            let fields = arr(&d["agent_request_form"]["fields"]).iter().map(pystr).collect::<Vec<_>>().join(", ");
            println!(
                "Request to add an agent: https://app.wrapbook.com{url} (asks for {})",
                if fields.is_empty() { "agent email".to_string() } else { fields }
            );
        }
    });
    Ok(())
}
