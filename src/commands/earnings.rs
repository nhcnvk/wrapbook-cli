//! Earnings: paystub breakdowns, yearly totals, accounting export and PDF batch download.
//! Read-only: every command here only GETs pages from Wrapbook. Port of commands/earnings.py.

use crate::core::allowances::abspath;
use crate::core::earnings as earn;
use crate::ctx::{Ctx, arg_flag, arg_i64, arg_str, cell, money_v, pystr, table};
use crate::error::Result;
use chrono::Datelike;
use clap::{Arg, ArgAction, ArgMatches, Command, builder::PossibleValuesParser, value_parser};
use serde_json::{Value, json};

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

fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "earnings",
            Command::new("stub")
                .about("Parsed paystub: earnings lines, taxes, deductions, net, linked items.")
                .arg(Arg::new("payment_id").value_name("PAYMENT_ID").required(true).value_parser(value_parser!(i64)))
                .arg(Arg::new("no_detail").long("no-detail").action(ArgAction::SetTrue)
                    .help("Skip the linked timecards/kit fees (faster; gross is shown as one line)")),
        ),
        (
            "earnings",
            Command::new("summary")
                .about("Totals for a year by production entity and project, with the kit-rental W-9/1099-MISC flag.")
                .arg(Arg::new("year").long("year").value_parser(value_parser!(i64))
                    .help("Calendar year by check date (default: this year)")),
        ),
        (
            "earnings",
            Command::new("export")
                .about("One row per paystub line (date, entity, project, type, amount); a stub's rows sum to its net.")
                .arg(Arg::new("year").long("year").required(true).value_parser(value_parser!(i64)))
                .arg(Arg::new("fmt").long("format").value_parser(PossibleValuesParser::new(["csv", "json"]))
                    .default_value("csv"))
                .arg(Arg::new("output").short('o').long("output").required(true)
                    .help("File to write ('-' for stdout)"))
                .arg(Arg::new("detail").long("detail").action(ArgAction::SetTrue)
                    .help("Split wages into regular / overtime / meal penalty from the linked timecards (slower)")),
        ),
        (
            "earnings",
            Command::new("stubs")
                .about("Download every paystub PDF for a year as <date>-<entity>-<id>.pdf.")
                .arg(Arg::new("year").long("year").required(true).value_parser(value_parser!(i64)))
                .arg(Arg::new("out_dir").short('o').long("output-dir").required(true).help("Directory for the PDFs"))
                .arg(Arg::new("overwrite").long("overwrite").action(ArgAction::SetTrue)
                    .help("Re-download files that already exist")),
        ),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    if group != "earnings" {
        return None;
    }
    Some(match sub {
        "stub" => stub(ctx, m),
        "summary" => summary(ctx, m),
        "export" => export(ctx, m),
        "stubs" => stubs(ctx, m),
        _ => return None,
    })
}

fn stub(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let id = arg_i64(m, "payment_id").unwrap_or(0);
    let data = earn::paystub(ctx.wb()?, id, !arg_flag(m, "no_detail"))?;
    ctx.emit(&data, |d| {
        println!(
            "Payment {}  \u{b7}  check date {}  \u{b7}  {}",
            pystr(g(d, "payment_id")), pystr(g(d, "check_date")), pystr(g(d, "status"))
        );
        println!(
            "{}  \u{b7}  {}  \u{b7}  {} ({})",
            pystr(g(d, "entity")), pystr(g(d, "project")), pystr(g(d, "job_title")), pystr(g(d, "classification"))
        );
        if truthy(g(d, "period_start")) {
            println!("Work period {} to {}", pystr(g(d, "period_start")), pystr(g(d, "period_end")));
        }
        println!("\nEarnings");
        let lines = [g(d, "earnings_detail"), g(d, "linked_items"), g(d, "earnings")]
            .into_iter()
            .find(|v| truthy(v))
            .unwrap_or(null());
        table(
            &["Type", "Item", "Hours", "Amount"],
            arr(lines)
                .iter()
                .map(|x| vec![cell(g(x, "type")), pystr(g(x, "label")), cell(if truthy(g(x, "hours")) { g(x, "hours") } else { null() }), money_v(g(x, "amount"))])
                .collect(),
        );
        if truthy(g(d, "deductions")) {
            println!("\nTaxes & deductions");
            table(
                &["Category", "Item", "Amount"],
                arr(g(d, "deductions"))
                    .iter()
                    .map(|x| vec![pystr(g(x, "category")), pystr(g(x, "label")), money_v(g(x, "amount"))])
                    .collect(),
            );
        }
        if truthy(g(d, "unitemized_deductions")) {
            println!("Deductions not itemised on this stub: {}", money_v(g(d, "unitemized_deductions")));
        }
        println!(
            "\nGross {}  \u{b7}  taxes {}  \u{b7}  total deductions {}  \u{b7}  net {}",
            money_v(g(d, "gross")), money_v(g(d, "taxes_total")), money_v(g(d, "total_deductions")),
            money_v(g(d, "net"))
        );
        for p in arr(g(d, "payments")) {
            println!("{}: {}  {}", pystr(g(p, "method")), pystr(g(p, "status")), money_v(g(p, "amount")));
        }
        for n in arr(g(d, "detail_notes")) {
            println!("! {}", pystr(n));
        }
        if g(g(d, "check"), "net_matches") == &json!(false) {
            println!("! Net does not equal gross minus deductions on this stub");
        }
        println!("(Wrapbook shows no YTD figures on paystubs; use `earnings summary` for year totals.)");
    });
    Ok(())
}

fn summary(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let y = arg_i64(m, "year").filter(|y| *y != 0).unwrap_or_else(|| chrono::Local::now().year() as i64);
    let data = earn::earnings_summary(ctx.wb()?, y)?;
    ctx.emit(&data, |d| {
        let t = g(d, "totals");
        println!(
            "{}: {} payments  \u{b7}  gross {}  \u{b7}  taxes {}  \u{b7}  net {}  \u{b7}  kit/box {}",
            pystr(g(d, "year")), pystr(g(t, "payments")), money_v(g(t, "gross")), money_v(g(t, "taxes")),
            money_v(g(t, "net")), money_v(g(t, "kit_rentals"))
        );
        if arr(g(d, "entities")).is_empty() {
            println!("No payments in this year.");
            return;
        }
        println!();
        table(
            &["Production entity", "Pays", "Gross", "Wages", "Kit/box", "Other allow.", "Taxes", "Net", "W-9/1099"],
            arr(g(d, "entities"))
                .iter()
                .map(|e| {
                    vec![
                        pystr(g(e, "entity")), pystr(g(e, "payments")), money_v(g(e, "gross")), money_v(g(e, "wages")),
                        money_v(g(e, "kit_rentals")), money_v(g(e, "other_allowances")), money_v(g(e, "taxes")),
                        money_v(g(e, "net")),
                        if truthy(g(e, "w9_1099_misc")) { "YES".into() } else { String::new() },
                    ]
                })
                .collect(),
        );
        println!("\nBy project");
        table(
            &["Production entity", "Project", "Pays", "Gross", "Kit/box", "Net"],
            arr(g(d, "entities"))
                .iter()
                .flat_map(|e| {
                    arr(g(e, "projects")).iter().map(move |p| {
                        vec![
                            pystr(g(e, "entity")), cell(g(p, "project")), pystr(g(p, "payments")),
                            money_v(g(p, "gross")), money_v(g(p, "kit_rentals")), money_v(g(p, "net")),
                        ]
                    })
                })
                .collect(),
        );
        if truthy(g(d, "w9_1099_misc_entities")) {
            let names: Vec<String> = arr(g(d, "w9_1099_misc_entities")).iter().map(pystr).collect();
            println!(
                "\n! Kit/box rentals of {}+ this year from: {}. Wrapbook asks for a W-9 and issues a 1099-MISC.",
                money_v(g(d, "w9_threshold")), names.join(", ")
            );
        }
        if !truthy(g(d, "matches_payments_list")) {
            println!("! Stub net total differs from the payments list ({})", money_v(g(d, "payments_list_net")));
        }
        if truthy(g(d, "unreconciled")) {
            let ids: Vec<String> = arr(g(d, "unreconciled")).iter().map(pystr).collect();
            println!("! Stubs where net != gross - deductions: [{}]", ids.join(", "));
        }
    });
    Ok(())
}

fn export(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let year = arg_i64(m, "year").unwrap_or(0);
    let fmt = arg_str(m, "fmt").unwrap_or("csv");
    let output = arg_str(m, "output").unwrap_or("");
    let (text, rows) = earn::export_year(ctx.wb()?, year, fmt, arg_flag(m, "detail"))?;
    if output == "-" {
        print!("{text}");
        return Ok(());
    }
    let abs = abspath(output);
    if let Some(dir) = std::path::Path::new(&abs).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(output, &text)?;
    let payments: std::collections::HashSet<String> = rows.iter().map(|r| pystr(g(r, "payment_id"))).collect();
    let info = json!({"path": abs, "format": fmt, "rows": rows.len(), "payments": payments.len(), "year": year});
    ctx.emit(&info, |d| {
        println!(
            "Wrote {} rows for {} payments to {}",
            pystr(g(d, "rows")), pystr(g(d, "payments")), pystr(g(d, "path"))
        )
    });
    Ok(())
}

fn stubs(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let year = arg_i64(m, "year").unwrap_or(0);
    let out_dir = arg_str(m, "out_dir").unwrap_or("");
    let data = earn::download_year_pdfs(ctx.wb()?, year, out_dir, arg_flag(m, "overwrite"))?;
    ctx.emit(&data, |d| {
        let items = arr(d);
        let new = items.iter().filter(|x| !truthy(g(x, "skipped"))).count();
        println!("{new} downloaded, {} already there, in {}", items.len() - new, abspath(out_dir));
        for x in items {
            let p = pystr(g(x, "path"));
            let base = std::path::Path::new(&p).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            println!("  {base}{}", if truthy(g(x, "skipped")) { "  (kept)" } else { "" });
        }
    });
    Ok(())
}
