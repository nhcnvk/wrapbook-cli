//! `onboarding flow` and `onboarding confirm-details` (the rest of the onboarding group is owned elsewhere).
//! Port of wrapbook_cli/core/onboarding_flow.py. Never fills, changes or e-signs anything.

use crate::core::onboarding as ob;
use crate::ctx::{Ctx, arg_flag, arg_i64, pystr};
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
        let text = d["text"].as_str().unwrap_or("");
        if !text.is_empty() {
            println!("\n{text}");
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
