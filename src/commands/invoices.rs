//! Contractor invoices, PCards and the agent (representation) request.
//! Port of wrapbook_cli/commands/invoices.py.

use crate::core::invoices as inv;
use crate::ctx::{Ctx, arg_flag, arg_i64, arg_str, cell, comma_int, money_v, pystr, table};
use crate::error::Result;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::Value;

fn project_opt() -> Arg {
    Arg::new("project").long("project").value_parser(value_parser!(i64))
}

fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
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

/// `x or ""` for table cells.
fn or_blank(v: &Value) -> String {
    if truthy(v) { cell(v) } else { String::new() }
}

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "invoice",
            Command::new("list")
                .about("Invoices on your contractor (invoice-based) projects.")
                .arg(project_opt().help("One project (default: every invoice-based project)")),
        ),
        (
            "invoice",
            Command::new("show")
                .about("One invoice: week, status, line items, amounts and payments.")
                .arg(Arg::new("invoice_id").required(true).value_parser(value_parser!(i64)))
                .arg(project_opt().help("Project id (default: found automatically)"))
                .arg(
                    Arg::new("no-items")
                        .long("no-items")
                        .action(ArgAction::SetTrue)
                        .help("Skip opening each line item (faster)"),
                ),
        ),
        (
            "invoice",
            Command::new("download")
                .about("Save the PDF(s) for an invoice. Wrapbook only has paystub PDFs for workers, one per payment.")
                .arg(Arg::new("invoice_id").required(true).value_parser(value_parser!(i64)))
                .arg(project_opt())
                .arg(
                    Arg::new("output")
                        .short('o')
                        .long("output")
                        .help("PDF path (default ./invoice-<id>.pdf)"),
                ),
        ),
        (
            "invoice",
            Command::new("weeks")
                .about("Weeks Wrapbook lets you start a new invoice for.")
                .arg(project_opt()),
        ),
        (
            "invoice",
            Command::new("new")
                .about("Start a week's invoice (START_DATE = week start from `invoice weeks`). Dry run unless --apply.")
                .arg(Arg::new("start_date").required(true))
                .arg(project_opt())
                .arg(
                    Arg::new("apply")
                        .long("apply")
                        .action(ArgAction::SetTrue)
                        .help("Actually create the invoice in Wrapbook"),
                ),
        ),
        (
            "pcard",
            Command::new("status")
                .about("Whether this account has any PCard (none so far: Wrapbook shows no PCard pages)."),
        ),
        (
            "agent",
            Command::new("request")
                .about("Ask the production to add your agent. Dry run unless --apply.")
                .arg(Arg::new("agent_email").required(true))
                .arg(project_opt())
                .arg(
                    Arg::new("apply")
                        .long("apply")
                        .action(ArgAction::SetTrue)
                        .help("Send the request (Wrapbook notifies the production company)"),
                ),
        ),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("invoice", "list") => invoice_list(ctx, m),
        ("invoice", "show") => invoice_show(ctx, m),
        ("invoice", "download") => invoice_download(ctx, m),
        ("invoice", "weeks") => invoice_weeks(ctx, m),
        ("invoice", "new") => invoice_new(ctx, m),
        ("pcard", "status") => pcard_status(ctx),
        ("agent", "request") => agent_request(ctx, m),
        _ => return None,
    })
}

fn invoice_project(ctx: &mut Ctx, project_id: Option<i64>, invoice_id: i64) -> Result<i64> {
    match project_id.filter(|p| *p != 0) {
        Some(p) => Ok(p),
        None => inv::find_invoice_project(ctx.wb()?, invoice_id),
    }
}

fn invoice_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let data = inv::list_invoices(ctx.wb()?, arg_i64(m, "project"))?;
    ctx.emit(&data, |d| {
        if arr(d).is_empty() {
            println!("No invoice-based (contractor) projects among your current projects.");
            return;
        }
        table(
            &["Project", "Invoice", "Week ending", "Items", "Gross", "Status", "Payments", "Created"],
            arr(d)
                .iter()
                .map(|i| {
                    let proj = if truthy(&i["project"]) { cell(&i["project"]) } else { cell(&i["project_id"]) };
                    vec![
                        proj,
                        cell(&i["invoice_id"]),
                        cell(&i["week_ending"]),
                        or_blank(&i["items"]),
                        money_v(&i["gross"]),
                        cell(&i["status"]),
                        or_blank(&i["payments"]),
                        cell(&i["created"]),
                    ]
                })
                .collect(),
        );
    });
    Ok(())
}

fn invoice_show(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let invoice_id = arg_i64(m, "invoice_id").unwrap_or(0);
    let pid = invoice_project(ctx, arg_i64(m, "project"), invoice_id)?;
    let data = inv::get_invoice(ctx.wb()?, pid, invoice_id, !arg_flag(m, "no-items"), 10)?;
    ctx.emit(&data, |d| {
        println!(
            "Invoice {}  week ending {}  {}",
            pystr(&d["invoice_id"]),
            pystr(&d["week_ending"]),
            pystr(&d["status"])
        );
        println!("  {}", pystr(&d["deal"]));
        println!(
            "  Gross {}  (items {})  payments {}  created {}",
            money_v(&d["gross"]),
            money_v(&d["items_total"]),
            if truthy(&d["payments"]) { pystr(&d["payments"]) } else { "-".into() },
            pystr(&d["created"])
        );
        for n in arr(&d["notices"]) {
            println!("  ! {}", pystr(n));
        }
        if !arr(&d["items"]).is_empty() {
            table(
                &["Date", "Type", "Units", "Total", "Status", "Payment", "Paystub"],
                arr(&d["items"])
                    .iter()
                    .map(|i| {
                        vec![
                            cell(&i["date"]),
                            cell(&i["type"]),
                            cell(&i["units"]),
                            money_v(&i["total"]),
                            cell(&i["status"]),
                            cell(&i["payment"]),
                            or_blank(&i["payment_id"]),
                        ]
                    })
                    .collect(),
            );
            for i in arr(&d["items"]) {
                if let Some(n) = i["notes"].as_str().filter(|s| !s.is_empty()) {
                    println!("  {} {}: {}", pystr(&i["type"]), pystr(&i["date"]), n.replace('\n', " / "));
                }
            }
        } else {
            println!("  No line items.");
        }
    });
    Ok(())
}

fn invoice_download(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let invoice_id = arg_i64(m, "invoice_id").unwrap_or(0);
    let out = arg_str(m, "output").map(str::to_string).unwrap_or_else(|| format!("invoice-{invoice_id}.pdf"));
    let pid = invoice_project(ctx, arg_i64(m, "project"), invoice_id)?;
    let data = inv::download_invoice(ctx.wb()?, pid, invoice_id, &out)?;
    ctx.emit(&data, |d| {
        for f in arr(&d["files"]) {
            println!(
                "Saved {} ({} bytes, payment {})",
                pystr(&f["path"]),
                comma_int(f["bytes"].as_i64().unwrap_or(0)),
                pystr(&f["payment_id"])
            );
        }
    });
    Ok(())
}

fn invoice_weeks(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project"))?;
    let data = inv::new_invoice_form(ctx.wb()?, pid)?;
    ctx.emit(&data, |d| {
        if truthy(&d["available"]) {
            table(
                &["Start date", "Week ending"],
                arr(&d["weeks"]).iter().map(|w| vec![cell(&w["start_date"]), cell(&w["week_ending"])]).collect(),
            );
        } else {
            println!("No new-invoice form on this project.");
        }
    });
    Ok(())
}

fn invoice_new(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let start = arg_str(m, "start_date").unwrap_or("").to_string();
    let pid = ctx.project_arg(arg_i64(m, "project"))?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Creating an invoice", false)?;
    }
    let data = inv::create_invoice(ctx.wb()?, pid, &start, apply)?;
    ctx.emit(&data, |d| {
        if truthy(&d["applied"]) {
            println!("Created invoice {} for week ending {}.", pystr(&d["invoice_id"]), pystr(&d["week_ending"]));
        } else {
            println!(
                "Dry run: would POST {} start_date={} (week ending {}). Add --apply to create it, then add expenses/kit fees to it.",
                pystr(&d["action"]),
                pystr(&d["start_date"]),
                pystr(&d["week_ending"])
            );
        }
    });
    Ok(())
}

fn pcard_status(ctx: &mut Ctx) -> Result<()> {
    let data = inv::pcard_status(ctx.wb()?)?;
    ctx.emit(&data, |d| {
        let links: String = arr(&d["links"])
            .iter()
            .map(|l| format!("\n  {}  {}", pystr(&l["text"]), pystr(&l["href"])))
            .collect();
        println!("{}{links}", pystr(&d["message"]));
    });
    Ok(())
}

fn agent_request(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let email = arg_str(m, "agent_email").unwrap_or("").to_string();
    let pid = ctx.project_arg(arg_i64(m, "project"))?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Requesting an agent", true)?;
    }
    let data = inv::request_agent(ctx.wb()?, pid, &email, apply)?;
    ctx.emit(&data, |d| {
        if truthy(&d["applied"]) {
            println!("Sent agent request for {email} on {}.", pystr(&d["project"]));
        } else {
            println!(
                "Dry run: would POST {} with agent email {email} ({}). Add --apply to notify the production company.",
                pystr(&d["action"]),
                pystr(&d["project"])
            );
        }
    });
    Ok(())
}
