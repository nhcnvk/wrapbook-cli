//! Hidden `debug` group: run one pure parser on a local file and print its JSON.
//!
//! `wrapbook-cli debug parse <parser> <file>` is what `tools/parity.py` drives to compare the
//! Rust parsers with the Python originals. Parsers are registered under their Python names.
//! Nothing here touches Chrome or Wrapbook.

use crate::core::{account, allowances, earnings, importers, invites, invoices, onboarding, parse};
use crate::ctx::{Ctx, arg_str, pretty};
use crate::error::{Result, WbError};
use clap::{Arg, ArgMatches, Command};
use serde_json::{Value, json};

type ParserFn = fn(&str) -> Result<Value>;

fn ok(v: Value) -> Result<Value> {
    Ok(v)
}

/// (Python name, Python module, input kind, parser). Input kind is "html" or "csv".
pub const PARSERS: &[(&str, &str, &str, ParserFn)] = &[
    ("parse_projects", "core.parse", "html", |h| ok(parse::parse_projects(h))),
    ("parse_project_details", "core.parse", "html", |h| ok(parse::parse_project_details(h))),
    ("parse_timecard", "core.parse", "html", |h| ok(parse::parse_timecard(h))),
    ("parse_timecard_form", "core.parse", "html", |h| ok(parse::parse_timecard_form(h))),
    ("parse_new_timecard_options", "core.parse", "html", |h| ok(parse::parse_new_timecard_options(h))),
    ("parse_kit_rental", "core.parse", "html", |h| ok(parse::parse_kit_rental(h))),
    ("parse_payments", "core.parse", "html", |h| ok(parse::parse_payments(h))),
    ("next_page_link", "core.parse", "html", |h| ok(json!(parse::next_page_link(h)))),
    ("parse_withholding_forms", "core.parse", "html", |h| ok(parse::parse_withholding_forms(h))),
    ("parse_year_end_forms", "core.parse", "html", |h| ok(parse::parse_year_end_forms(h))),
    ("parse_project_documents", "core.parse", "html", |h| ok(parse::parse_project_documents(h))),
    ("parse_onboarding_flags", "core.parse", "html", |h| ok(parse::parse_onboarding_flags(h))),
    ("parse_worker_profile", "core.parse", "html", |h| ok(parse::parse_worker_profile(h))),
    ("parse_allowance_form", "core.allowances_ext", "html", allowances::parse_allowance_form),
    ("parse_allowance_view", "core.allowances_ext", "html", allowances::parse_allowance_view),
    ("parse_paystub", "core.earnings", "html", |h| ok(earnings::parse_paystub(h))),
    ("parse_timecard_wages", "core.earnings", "html", |h| ok(earnings::parse_timecard_wages(h))),
    ("total_pages", "core.earnings", "html", |h| ok(json!(earnings::total_pages(h)))),
    ("parse_worker_header", "core.account", "html", |h| ok(account::parse_worker_header(h))),
    ("parse_worker_links", "core.account", "html", |h| ok(account::parse_worker_links(h))),
    ("parse_user_settings", "core.account", "html", |h| ok(account::parse_user_settings(h))),
    ("parse_notification_settings", "core.account", "html", |h| ok(account::parse_notification_settings(h))),
    ("parse_support_files", "core.account", "html", |h| ok(account::parse_support_files(h))),
    ("parse_sick_leave", "core.account", "html", |h| ok(account::parse_sick_leave(h))),
    ("parse_sick_leave_form", "core.account", "html", account::parse_sick_leave_form),
    ("parse_notes_drawer", "core.account", "html", |h| ok(account::parse_notes_drawer(h))),
    ("parse_notes", "core.account", "html", |h| ok(account::parse_notes(h))),
    ("parse_notes_count", "core.account", "html", |h| ok(json!(account::parse_notes_count(h)))),
    ("parse_project_contacts", "core.account", "html", |h| ok(account::parse_project_contacts(h))),
    ("parse_agent_request_form", "core.account", "html", |h| ok(account::parse_agent_request_form(h))),
    ("parse_project_header", "core.invoices", "html", |h| ok(invoices::parse_project_header(h))),
    ("parse_invoice", "core.invoices", "html", |h| ok(invoices::parse_invoice(h, None))),
    ("parse_item", "core.invoices", "html", |h| ok(invoices::parse_item(h))),
    ("parse_new_invoice_form", "core.invoices", "html", |h| ok(invoices::parse_new_invoice_form(h))),
    ("parse_agent_form", "core.invoices", "html", |h| ok(invoices::parse_agent_form(h))),
    ("pcard_links", "core.invoices", "html", |h| ok(invoices::pcard_links(h))),
    ("parse_invites", "core.invites", "html", |h| ok(invites::parse_invites(h))),
    ("steps", "core.onboarding_flow", "html", |h| ok(onboarding::steps(h))),
    ("parse_crewcall_report", "core.importers", "csv", importers::parse_crewcall_report),
    // Diagnostic: `[l.strip() for l in _soup(html).get_text("\n").splitlines() if l.strip()]`.
    ("soup_lines", "core.parse", "html", |h| ok(json!(crate::html::lines(crate::html::root(&crate::html::soup(h)))))),
    ("crewcall_to_days", "core.importers", "csv", |t| {
        let report = importers::parse_crewcall_report(t)?;
        let (days, warnings) = importers::crewcall_to_days(&report)?;
        Ok(json!([days, warnings]))
    }),
];

fn find(name: &str) -> Option<&'static (&'static str, &'static str, &'static str, ParserFn)> {
    let name = if name == "onboarding_steps" { "steps" } else { name };
    PARSERS.iter().find(|p| p.0 == name)
}

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "debug",
            Command::new("parse")
                .about("Run one parser on a local HTML (or Crew Call CSV) file and print its JSON.")
                .arg(Arg::new("parser").required(true))
                .arg(Arg::new("file").required(true)),
        ),
        ("debug", Command::new("parsers").about("List the parsers `debug parse` knows.")),
        ("debug", Command::new("commands").about("Dump every command, argument and option as JSON (CLI parity checks).")),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("debug", "parse") => run_parse(m),
        ("debug", "parsers") => {
            let list: Vec<Value> =
                PARSERS.iter().map(|(n, module, kind, _)| json!({"name": n, "module": module, "input": kind})).collect();
            ctx.emit(&json!(list), |_| {
                for (n, module, kind, _) in PARSERS {
                    println!("{n:30} {module:22} {kind}");
                }
            });
            Ok(())
        }
        ("debug", "commands") => {
            let mut out = Vec::new();
            walk(&crate::cli::build(), &mut vec![], &mut out);
            println!("{}", pretty(&json!(out)));
            Ok(())
        }
        _ => return None,
    })
}

macro_rules! vp {
    ($t:ty) => {{
        let p: clap::builder::ValueParser = clap::value_parser!($t).into();
        p.type_id()
    }};
}

fn type_name(a: &clap::Arg) -> &'static str {
    let id = a.get_value_parser().type_id();
    if id == vp!(i64) {
        "int"
    } else if id == vp!(f64) {
        "float"
    } else if id == vp!(bool) {
        "bool"
    } else {
        "str"
    }
}

fn walk(c: &Command, path: &mut Vec<String>, out: &mut Vec<Value>) {
    let params: Vec<Value> = c
        .get_arguments()
        .filter(|a| !["help", "version", "json", "dry-run"].contains(&a.get_id().as_str()))
        .map(|a| {
            let flag = matches!(a.get_action(), clap::ArgAction::SetTrue | clap::ArgAction::SetFalse);
            let choices: Vec<String> =
                a.get_possible_values().iter().map(|p| p.get_name().to_string()).collect();
            json!({
                "name": a.get_id().as_str(),
                "long": a.get_long().map(|l| format!("--{l}")),
                "aliases": a.get_all_aliases().unwrap_or_default().iter().map(|l| format!("--{l}")).collect::<Vec<_>>(),
                "short_aliases": a.get_all_short_aliases().unwrap_or_default().iter().map(|l| format!("-{l}")).collect::<Vec<_>>(),
                "short": a.get_short().map(|s| format!("-{s}")),
                "positional": a.is_positional(),
                "required": a.is_required_set(),
                "flag": flag,
                "multiple": matches!(a.get_action(), clap::ArgAction::Append),
                "type": if flag { "bool" } else { type_name(a) },
                "choices": choices,
                "default": a.get_default_values().first().map(|d| d.to_string_lossy().to_string()),
            })
        })
        .collect();
    if !path.is_empty() {
        out.push(json!({"path": path.join(" "), "hidden": c.is_hide_set(), "params": params}));
    }
    for sc in c.get_subcommands() {
        path.push(sc.get_name().to_string());
        walk(sc, path, out);
        path.pop();
    }
}

/// Always prints JSON (the parser's result, or `{"error", "message"}` with exit code 1).
fn run_parse(m: &ArgMatches) -> Result<()> {
    let name = arg_str(m, "parser").unwrap_or("");
    let file = arg_str(m, "file").unwrap_or("");
    let Some((_, _, _, f)) = find(name) else {
        return Err(WbError::usage(format!("Unknown parser {name:?}. See `debug parsers`.")));
    };
    let bytes = std::fs::read(file)?;
    let text = String::from_utf8_lossy(&bytes);
    let out = f(&text)?;
    println!("{}", pretty(&out));
    Ok(())
}
