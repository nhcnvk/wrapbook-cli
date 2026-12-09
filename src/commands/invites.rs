//! invite list / invite accept. Port of wrapbook_cli/commands/invites.py.

use crate::core::invites as inv;
use crate::ctx::{Ctx, arg_flag, arg_str, cell, pystr, table};
use crate::error::Result;
use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Value, json};

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        ("invite", Command::new("list").about("Project invites waiting for you to accept.")),
        (
            "invite",
            Command::new("accept")
                .about("Accept an invite (WHICH = token, or part of the project/company name). Preview unless --apply.")
                .arg(Arg::new("which").required(true))
                .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Actually accept the invite")),
        ),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("invite", "list") => invite_list(ctx),
        ("invite", "accept") => invite_accept(ctx, m),
        _ => return None,
    })
}

fn invite_list(ctx: &mut Ctx) -> Result<()> {
    let data = inv::pending(ctx.wb()?)?;
    ctx.emit(&data, |d| {
        let list = d.as_array().map(Vec::as_slice).unwrap_or(&[]);
        if list.is_empty() {
            println!("No pending invites.");
            return;
        }
        table(
            &["Token", "Project", "Company", "Job", "Dates", "Rate"],
            list.iter()
                .map(|i| {
                    let tok: String = i["token"].as_str().unwrap_or("").chars().take(8).collect();
                    vec![format!("{tok}…"), cell(&i["project"]), cell(&i["company"]), cell(&i["job_title"]), cell(&i["dates"]), cell(&i["rate"])]
                })
                .collect(),
        );
    });
    Ok(())
}

fn invite_accept(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let which = arg_str(m, "which").unwrap_or("").to_string();
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Accepting an invite", false)?;
    }
    let wb = ctx.wb()?;
    let item = inv::find(&inv::pending(wb)?, &which)?;
    let res = if !apply {
        json!({"applied": false, "invite": item})
    } else {
        let landed = inv::accept(wb, &item)?;
        let mut r = json!({"applied": true, "invite": item});
        if let (Some(o), Some(l)) = (r.as_object_mut(), landed.as_object()) {
            for (k, v) in l {
                o.insert(k.clone(), v.clone());
            }
        }
        r
    };
    ctx.emit(&res, |r| {
        let i = &r["invite"];
        if r["applied"] == Value::Bool(true) {
            println!("Accepted {} ({}). Wrapbook opened {}.", pystr(&i["project"]), pystr(&i["company"]), pystr(&r["landed_on"]));
        } else {
            println!(
                "Would accept {} ({}), {}, {}, {}. Add --apply to accept.",
                pystr(&i["project"]),
                pystr(&i["company"]),
                pystr(&i["job_title"]),
                pystr(&i["dates"]),
                pystr(&i["rate"])
            );
        }
    });
    Ok(())
}
