//! `onboarding flow` and `onboarding confirm-details` (the rest of the onboarding group is owned elsewhere).
//! Port of wrapbook_cli/core/onboarding_flow.py. Never fills, changes or e-signs anything.

use crate::core::onboarding as ob;
use crate::ctx::{Ctx, arg_flag, arg_i64, arg_str, pystr, table};
use crate::error::Result;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::Value;

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "onboarding",
            Command::new("flow")
                .about("Where an onboarding wizard is: its steps and the current page.")
                .arg(Arg::new("wizard_id").required(true).value_parser(value_parser!(i64))),
        ),
        (
            "onboarding",
            Command::new("docs")
                .about("Download the PDFs of the documents to sign on the wizard's Startwork step. Read-only: GETs only, never signs or ticks. Opening a document page may mark it viewed in Wrapbook.")
                .arg(Arg::new("wizard_id").required(true).value_parser(value_parser!(i64)))
                .arg(
                    Arg::new("out")
                        .short('o')
                        .long("out")
                        .default_value("wrapbook-onboarding-docs")
                        .help("Output directory"),
                ),
        ),
        (
            "onboarding",
            Command::new("confirm-details")
                .about("Confirm step 1 (personal details) exactly as pre-filled. Dry run unless --apply. Never changes fields or e-signs.")
                .arg(Arg::new("wizard_id").required(true).value_parser(value_parser!(i64)))
                .arg(
                    Arg::new("apply")
                        .long("apply")
                        .action(ArgAction::SetTrue)
                        .help("Click Next on the personal details step"),
                ),
        ),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("onboarding", "flow") => flow(ctx, m),
        ("onboarding", "docs") => docs(ctx, m),
        ("onboarding", "confirm-details") => confirm(ctx, m),
        _ => return None,
    })
}

fn flow(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let wid = arg_i64(m, "wizard_id").unwrap_or(0);
    let data = ob::current(ctx.wb()?, wid)?;
    ctx.emit(&data, |d| {
        println!("Onboarding wizard {} is at {}", pystr(&d["wizard_id"]), pystr(&d["at"]));
        match d["steps"].as_array() {
            Some(s) if !s.is_empty() => {
                for st in s {
                    println!("  {}  {}", pystr(&st["step"]), pystr(&st["href"]));
                }
            }
            _ => println!("  (no steps listed)"),
        }
        let items = d["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if !items.is_empty() {
            println!();
            let rows = items
                .iter()
                .map(|i| {
                    vec![
                        pystr(&i["title"]),
                        pystr(&i["kind"]),
                        if i["optional"] == Value::Bool(true) { "optional".into() } else { "required".into() },
                        i["status"].as_str().unwrap_or("-").to_string(),
                        pystr(&i["subtitle"]),
                    ]
                })
                .collect();
            table(&["Item", "Kind", "", "Status", "Note"], rows);
        }
        let text = d["text"].as_str().unwrap_or("");
        if !text.is_empty() {
            println!("\n{text}");
        }
    });
    Ok(())
}

fn docs(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let wid = arg_i64(m, "wizard_id").unwrap_or(0);
    let out = arg_str(m, "out").unwrap_or("wrapbook-onboarding-docs").to_string();
    let data = ob::download_docs(ctx.wb()?, wid, &out)?;
    ctx.emit(&data, |d| {
        let rows = d.as_array().map(Vec::as_slice).unwrap_or(&[]);
        if rows.is_empty() {
            println!("No documents to sign on the wizard's current step (open the Startwork step first).");
        }
        for f in rows {
            println!("Saved {} ({} bytes): {}", pystr(&f["title"]), pystr(&f["bytes"]), pystr(&f["path"]));
        }
    });
    Ok(())
}

fn confirm(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let wid = arg_i64(m, "wizard_id").unwrap_or(0);
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Confirming onboarding personal details", false)?;
    }
    let data = ob::confirm_personal_details(ctx.wb()?, wid, apply)?;
    ctx.emit(&data, |d| {
        if d["applied"] == Value::Bool(true) {
            println!("Confirmed personal details; Wrapbook opened {}.", pystr(&d["after_url"]));
            for e in d["errors"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                println!("! {}", pystr(e));
            }
        } else {
            println!(
                "Dry run: worker type {}, {} fields pre-filled, missing required: {}. Add --apply to click Next.",
                pystr(&d["worker_type"]),
                pystr(&d["fields"]),
                crate::core::account::pyrepr(&d["missing_required"])
            );
        }
    });
    Ok(())
}
