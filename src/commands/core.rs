//! Core commands: project, week, timecard, kit, allowance types, status, import, export, tax,
//! onboarding status, docs, config. Port of the matching commands in wrapbook_cli/cli.py.

use crate::core::timecard::py_repr;
use crate::core::{documents, importers, kit, projects, status, timecard as tc_mod, writes};
use crate::ctx::{Ctx, arg_f64, arg_flag, arg_i64, arg_many, arg_str, comma_int, fmt_g, money_v, pystr, table};
use crate::error::{Result, WbError, wb as wberr};
use crate::{bail, err};
use clap::builder::PossibleValuesParser;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde_json::{Map, Value, json};

// ── helpers ──────────────────────────────────────────────────────────────

/// A UsageError that exits 1 (Python's `handle_error(click.UsageError(...))`).
fn usage1(msg: impl Into<String>) -> WbError {
    WbError { kind: "UsageError", message: msg.into(), usage: false }
}

fn exists_file(s: &str) -> std::result::Result<String, String> {
    if std::path::Path::new(s).is_file() { Ok(s.to_string()) } else { Err(format!("File '{s}' does not exist.")) }
}

fn arr(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn c(v: &Value) -> String {
    crate::ctx::cell(v)
}

fn project_opt() -> Arg {
    Arg::new("project_id").long("project").value_name("INTEGER").value_parser(value_parser!(i64))
}

fn pos_i64(name: &'static str, required: bool) -> Arg {
    Arg::new(name).value_name(&*Box::leak(name.to_uppercase().into_boxed_str())).required(required).value_parser(value_parser!(i64))
}

/// Python `repr(x)` of a JSON value.
fn py_repr_value(v: &Value) -> String {
    match v {
        Value::String(s) => py_repr(s),
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr_value).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", py_repr(k), py_repr_value(v))).collect::<Vec<_>>().join(", ")
        ),
        other => pystr(other),
    }
}

/// Python `str(x)` of a JSON value.
fn py_str_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => py_repr_value(other),
    }
}

fn join_meal(v: &Value) -> String {
    match v.as_array() {
        Some(a) if !a.is_empty() => a.iter().map(|x| x.as_str().unwrap_or("")).collect::<Vec<_>>().join("-"),
        _ => String::new(),
    }
}

fn abspath(p: &str) -> String {
    documents::abspath(p)
}

// ── commands ─────────────────────────────────────────────────────────────

pub fn commands() -> Vec<(&'static str, Command)> {
    vec![
        ("project", Command::new("list").about("List current (and optionally past) projects.")
            .arg(Arg::new("past").long("past").action(ArgAction::SetTrue).help("Include the past-projects table"))),
        ("project", Command::new("show").about("Timecards (submissions) on a project.").arg(pos_i64("project_id", false))),
        ("project", Command::new("use").about("Pin a project for the following commands.").arg(pos_i64("project_id", true))),
        ("week", Command::new("list").about("List workweeks open for a new timecard.").arg(project_opt())),
        ("week", Command::new("new")
            .about("Create a new draft timecard for the week starting START_DATE (YYYY-MM-DD).")
            .arg(Arg::new("start_date").value_name("START_DATE").required(true))
            .arg(project_opt())
            .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Actually create the timecard"))),
        ("timecard", Command::new("use").about("Pin a timecard (submission) for set-day/save/kit commands.")
            .arg(pos_i64("submission_id", true)).arg(project_opt())),
        ("timecard", Command::new("show").about("Days, hours, wages and allowances exactly as Wrapbook computed them.")
            .arg(pos_i64("submission_id", false)).arg(project_opt())),
        ("timecard", Command::new("set-day")
            .about("Stage one day's times (DATE = YYYY-MM-DD). Nothing is sent until `timecard save --apply`.")
            .arg(Arg::new("date").value_name("DATE").required(true))
            .arg(Arg::new("start").long("start").required(true).help("Call/start time, e.g. 07:00, 7am, 7.5"))
            .arg(Arg::new("end").long("end").required(true).help("Wrap/end time, e.g. 19:30, 7:30pm"))
            .arg(Arg::new("meals").long("meal").action(ArgAction::Append)
                .help("Meal break range, e.g. 13:00-13:30 (repeat for meal 2)"))
            .arg(Arg::new("rate").long("rate").value_name("RATE")
                .help("Rate for the day: exact rate id or part of its label (see `timecard rates`); must match one"))),
        ("timecard", Command::new("clear-day").about("Stage clearing all times on DATE.")
            .arg(Arg::new("date").value_name("DATE").required(true))),
        ("timecard", Command::new("copy-day").about("Stage TO_DATE with the same times as the staged FROM_DATE.")
            .arg(Arg::new("from_date").value_name("FROM_DATE").required(true))
            .arg(Arg::new("to_date").value_name("TO_DATE").required(true))),
        ("timecard", Command::new("rates").about("List the rates you can pick per day on a draft timecard (for --rate).")
            .arg(pos_i64("submission_id", false)).arg(project_opt())),
        ("timecard", Command::new("staged").about("Show staged (unsaved) day edits.")),
        ("timecard", Command::new("unstage").about("Drop one staged day, or all staged days.")
            .arg(Arg::new("date").value_name("DATE"))),
        ("timecard", Command::new("save")
            .about("Fill the staged days into the Wrapbook draft. Without --apply, show the exact form data only.")
            .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Click Save in Wrapbook (draft only, never submits)"))
            .arg(project_opt())
            .arg(pos_i64("submission_id", false))),
        ("timecard", Command::new("submit")
            .about("Submit a saved draft for approval. Without --confirm, only shows what would be clicked.")
            .arg(Arg::new("confirm").long("confirm").action(ArgAction::SetTrue).help("Tick the attestation and submit for approval"))
            .arg(project_opt())
            .arg(pos_i64("submission_id", false))),
        ("kit", Command::new("add").about("Add a kit/box fee to the pinned timecard. Dry run unless --apply.")
            .arg(Arg::new("date").long("date").required(true).help("Date of expense, YYYY-MM-DD"))
            .arg(Arg::new("daily").long("daily").required(true).value_name("FLOAT").value_parser(value_parser!(f64))
                .help("Amount per unit (per day)"))
            .arg(Arg::new("units").long("units").value_name("FLOAT").value_parser(value_parser!(f64)).default_value("1")
                .help("Units (days)"))
            .arg(Arg::new("items").long("items").help("Kit list text for 'List kit items'"))
            .arg(Arg::new("items_file").long("items-file").value_name("FILE").value_parser(exists_file)
                .help("Read the kit list from a file"))
            .arg(Arg::new("files").long("file").value_name("FILE").action(ArgAction::Append).value_parser(exists_file)
                .help("Attach an inventory sheet or quote (repeatable)"))
            .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue).help("Save the kit fee in Wrapbook"))
            .arg(project_opt())
            .arg(Arg::new("submission_id").long("timecard").value_name("INTEGER").value_parser(value_parser!(i64)))),
        ("kit", Command::new("list").about("Kit/box fees on a timecard, with their item lists.")
            .arg(project_opt()).arg(pos_i64("submission_id", false))),
        ("allowance", Command::new("types").about("Allowance/expense types this production has enabled for you.")
            .arg(project_opt()).arg(pos_i64("submission_id", false))),
        ("status", Command::new("submissions").about("Timecard status across projects.")
            .arg(project_opt().help("One project (default: every current project)"))),
        ("status", Command::new("payments").about("Payments issued to you (net pay, paystub links).")
            .arg(project_opt())
            .arg(Arg::new("max_pages").long("max-pages").value_name("INTEGER").value_parser(value_parser!(i64)).default_value("20"))),
        ("status", Command::new("paystub").about("Download a paystub PDF.")
            .arg(pos_i64("payment_id", true))
            .arg(Arg::new("output").short('o').long("output").help("PDF path (default ./paystub-<id>.pdf)"))),
        ("import", Command::new("crewcall").about("Read a Crew Call job report CSV and preview (or stage) its days.")
            .arg(Arg::new("report_csv").value_name("REPORT_CSV").required(true).value_parser(exists_file))
            .arg(Arg::new("stage").long("stage").action(ArgAction::SetTrue).help("Stage the days for `timecard save`"))
            .arg(Arg::new("rate").long("rate").value_name("RATE")
                .help("Rate for the day: exact rate id or part of its label (see `timecard rates`); must match one"))),
        ("import", Command::new("crewcall-xero")
            .about("Read Crew Call's Xero invoice CSV and preview its days, lunch, mileage and kit (preview only).")
            .arg(Arg::new("xero_csv").value_name("XERO_CSV").required(true).value_parser(exists_file))),
        ("export", Command::new("week").about("Export a timecard's days and allowances as CSV or JSON.")
            .arg(pos_i64("submission_id", false))
            .arg(project_opt())
            .arg(Arg::new("fmt").long("format").value_parser(PossibleValuesParser::new(["csv", "json"])).default_value("csv"))
            .arg(Arg::new("output").short('o').long("output").help("File to write (default stdout)"))),
        ("tax", Command::new("list").about("List withholding forms and year-end tax forms.")
            .arg(Arg::new("year").long("year").value_name("INTEGER").value_parser(value_parser!(i64))
                .help("Only year-end forms for this tax year"))),
        ("tax", Command::new("download")
            .about("Save tax documents as PDFs (e.g. --year 2025 for this filing season's W-2s and 1099s).")
            .arg(Arg::new("year").long("year").value_name("INTEGER").value_parser(value_parser!(i64)).help("Tax year (year-end forms)"))
            .arg(Arg::new("kind").long("kind").value_parser(PossibleValuesParser::new(["all", "year-end", "withholding"])).default_value("all"))
            .arg(Arg::new("ids").long("id").value_name("INTEGER").action(ArgAction::Append).value_parser(value_parser!(i64))
                .help("Specific year-end form id(s) from `tax list`"))
            .arg(Arg::new("out_dir").short('o').long("output").default_value("wrapbook-tax").help("Folder for the PDFs"))),
        ("onboarding", Command::new("status").about("What's done and what's still pending, per project and for your account.")
            .arg(project_opt().help("One project (default: all current projects)"))),
        ("docs", Command::new("list").about("List a project's documents and signature status.").arg(pos_i64("project_id", false))),
        ("docs", Command::new("download").about("Save a project's start paperwork PDFs.")
            .arg(pos_i64("project_id", false))
            .arg(Arg::new("out_dir").short('o').long("output").default_value("wrapbook-docs"))),
        ("config", Command::new("show").about("Show pinned project/timecard, settings and the session file path.")),
        ("config", Command::new("set")
            .about("Set a setting: writes_verified (real saves) or submit_verified (timecard submit, agent requests).")
            .arg(Arg::new("key").value_name("KEY").required(true)
                .value_parser(PossibleValuesParser::new(["writes_verified", "submit_verified"])))
            .arg(Arg::new("value").value_name("VALUE").required(true).value_parser(PossibleValuesParser::new(["true", "false"])))),
    ]
}

pub fn dispatch(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("project", "list") => project_list(ctx, m),
        ("project", "show") => project_show(ctx, m),
        ("project", "use") => project_use(ctx, m),
        ("week", "list") => week_list(ctx, m),
        ("week", "new") => week_new(ctx, m),
        ("timecard", "use") => timecard_use(ctx, m),
        ("timecard", "show") => timecard_show(ctx, m),
        ("timecard", "set-day") => timecard_set_day(ctx, m),
        ("timecard", "clear-day") => timecard_clear_day(ctx, m),
        ("timecard", "copy-day") => timecard_copy_day(ctx, m),
        ("timecard", "rates") => timecard_rates(ctx, m),
        ("timecard", "staged") => timecard_staged(ctx),
        ("timecard", "unstage") => timecard_unstage(ctx, m),
        ("timecard", "save") => timecard_save(ctx, m),
        ("timecard", "submit") => timecard_submit(ctx, m),
        ("kit", "add") => kit_add(ctx, m),
        ("kit", "list") => kit_list(ctx, m),
        ("allowance", "types") => allowance_types(ctx, m),
        ("status", "submissions") => status_submissions(ctx, m),
        ("status", "payments") => status_payments(ctx, m),
        ("status", "paystub") => status_paystub(ctx, m),
        ("import", "crewcall") => import_crewcall(ctx, m),
        ("import", "crewcall-xero") => import_crewcall_xero(ctx, m),
        ("export", "week") => export_week(ctx, m),
        ("tax", "list") => tax_list(ctx, m),
        ("tax", "download") => tax_download(ctx, m),
        ("onboarding", "status") => onboarding_status(ctx, m),
        ("docs", "list") => docs_list(ctx, m),
        ("docs", "download") => docs_download(ctx, m),
        ("config", "show") => config_show(ctx),
        ("config", "set") => config_set(ctx, m),
        _ => return None,
    })
}

// ── projects / weeks ─────────────────────────────────────────────────────

fn project_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let data = projects::list_projects(ctx.wb()?, arg_flag(m, "past"))?;
    ctx.emit(&data, |d| {
        table(
            &["ID", "Project", "Company", "Job", "Dates", "Rate", "Kit"],
            arr(&d["current"]).iter()
                .map(|p| vec![c(&p["id"]), c(&p["name"]), c(&p["company"]), c(&p["job_title"]), c(&p["dates"]), c(&p["rate"]), c(&p["kit_rate"])])
                .collect(),
        );
        if !arr(&d["past"]).is_empty() {
            println!("\nPast projects");
            table(&["ID", "Project", "Company", "Job"],
                  arr(&d["past"]).iter().map(|p| vec![c(&p["id"]), c(&p["name"]), c(&p["company"]), c(&p["job_title"])]).collect());
        }
    });
    Ok(())
}

fn project_show(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let data = projects::project_details(ctx.wb()?, pid)?;
    ctx.emit(&data, |d| {
        table(
            &["Timecard", "Week ending", "Days", "Hours", "Allow.", "Gross", "Status", "Payments", "Editable"],
            arr(&d["submissions"]).iter()
                .map(|s| vec![c(&s["id"]), c(&s["week_ending"]), c(&s["days"]), c(&s["hours"]), c(&s["allowances"]),
                              money_v(&s["gross"]), c(&s["status"]), c(&s["payments"]),
                              if s["editable"] == true { "yes".into() } else { String::new() }])
                .collect(),
        )
    });
    Ok(())
}

fn project_use(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = arg_i64(m, "project_id").unwrap();
    let data = projects::list_projects(ctx.wb()?, true)?;
    let name = arr(&data["current"]).iter().chain(arr(&data["past"]).iter())
        .find(|p| p["id"].as_i64() == Some(pid))
        .map(|p| p["name"].clone());
    let Some(name) = name else { return Err(wberr(format!("Project {pid} is not in your project list"))) };
    ctx.session.use_project(pid, name.as_str());
    ctx.emit(&json!({"project_id": pid, "project_name": name}), |_| println!("Using project {pid}: {}", pystr(&name)));
    Ok(())
}

fn week_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let data = projects::open_weeks(ctx.wb()?, pid)?;
    ctx.emit(&data, |d| {
        if !arr(d).is_empty() {
            table(&["Week start", "Week ending"], arr(d).iter().map(|w| vec![c(&w["start_date"]), c(&w["week_ending"])]).collect());
        } else {
            println!("No open workweeks. Ask the production coordinator to open the dates.");
        }
    });
    Ok(())
}

fn week_new(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let start_date = arg_str(m, "start_date").unwrap().to_string();
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Creating a timecard", false)?;
    }
    let data = writes::create_timecard(ctx.wb()?, pid, &start_date, apply)?;
    ctx.emit(&data, |d| {
        if d["applied"] == true {
            println!("Created draft timecard: {}", pystr(&d["after_url"]));
        } else {
            println!("Dry run: would open a timecard for week starting {start_date}. Add --apply to create it.");
        }
    });
    Ok(())
}

// ── timecards ────────────────────────────────────────────────────────────

fn timecard_use(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let sid = arg_i64(m, "submission_id").unwrap();
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let wb = ctx.wb()?;
    let d = projects::project_details(wb, pid)?;
    let Some(row) = arr(&d["submissions"]).iter().find(|s| s["id"].as_i64() == Some(sid)).cloned() else {
        return Err(wberr(format!("Timecard {sid} is not on project {pid}")));
    };
    let form = if row["editable"] == true { projects::timecard_form(wb, pid, sid)? } else { json!({}) };
    let week_start = form.get("week_start").cloned().unwrap_or(Value::Null);
    if ctx.session.get_i64("project_id") != Some(pid) {
        ctx.session.use_project(pid, None);
    }
    ctx.session.use_timecard(sid, row["week_ending"].as_str(), week_start.as_str());
    let out = json!({"submission_id": sid, "week_ending": row["week_ending"], "status": row["status"],
                     "editable": row["editable"], "week_start": week_start});
    ctx.emit(&out, |d| {
        println!(
            "Using timecard {sid} (week ending {}, {}){}",
            pystr(&d["week_ending"]), pystr(&d["status"]),
            if d["editable"] == true { "" } else { ". Read-only: it's no longer a draft." }
        )
    });
    Ok(())
}

fn timecard_show(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let data = projects::timecard(ctx.wb()?, pid, sid)?;
    ctx.emit(&data, |d| {
        println!("Week ending {}  ·  {}  ·  gross {}  ·  payments {}",
                 pystr(&d["week_ending"]), pystr(&d["status"]), money_v(&d["gross"]), pystr(&d["payment"]));
        for n in arr(&d["notices"]) {
            println!("! {}", pystr(n));
        }
        if !arr(&d["days"]).is_empty() {
            table(
                &["Day", "Start", "Meal 1", "Meal 2", "End", "Worked", "Recognized", "Gross"],
                arr(&d["days"]).iter()
                    .map(|x| vec![c(&x["day"]), c(&x["times"]["Start"]), join_meal(&x["times"]["Meal 1"]), join_meal(&x["times"]["Meal 2"]),
                                  c(&x["times"]["End"]), c(&x["items"]["Time Worked"]), c(&x["items"]["Time Recognized"]),
                                  money_v(&x["gross"])])
                    .collect(),
            );
        } else {
            println!("No days entered.");
        }
        if !arr(&d["allowances"]).is_empty() {
            println!("\nAllowances & expenses");
            table(
                &["Date", "Type", "Units", "Status", "Payment", "Total"],
                arr(&d["allowances"]).iter()
                    .map(|a| vec![c(&a["date"]), c(&a["type"]), c(&a["units"]), c(&a["status"]), c(&a["payment"]), money_v(&a["total"])])
                    .collect(),
            );
        }
    });
    Ok(())
}

fn timecard_set_day(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let date = arg_str(m, "date").unwrap().to_string();
    let meals = arg_many(m, "meals");
    let mut day = tc_mod::build_day(&date, arg_str(m, "start"), arg_str(m, "end"), &meals, false)?;
    if let Some(r) = arg_str(m, "rate") {
        tc_mod::set_rate(&mut day, r)?;
    }
    ctx.session.stage(day.clone());
    ctx.emit(&day, |d| {
        let s = &d["summary"];
        let meals_txt = if arr(&s["meals"]).is_empty() {
            String::new()
        } else {
            format!(" meals {}", arr(&s["meals"]).iter().map(pystr).collect::<Vec<_>>().join(", "))
        };
        let rate_txt = s["rate"].as_str().map(|r| format!(" rate {}", py_repr(r))).unwrap_or_default();
        println!("Staged {date}: {}-{}{meals_txt}{rate_txt} ({} h on the clock)", pystr(&s["start"]), pystr(&s["end"]), pystr(&s["hours_on_clock"]));
        for w in arr(&d["warnings"]) {
            println!("! {}", pystr(w));
        }
    });
    Ok(())
}

fn timecard_clear_day(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let date = arg_str(m, "date").unwrap().to_string();
    let day = tc_mod::build_day(&date, None, None, &[], true)?;
    ctx.session.stage(day.clone());
    ctx.emit(&day, |_| println!("Staged clearing {date}"));
    Ok(())
}

fn timecard_copy_day(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let from = arg_str(m, "from_date").unwrap().to_string();
    let to = arg_str(m, "to_date").unwrap().to_string();
    let src = ctx.session.data.get("staged").and_then(|s| s.get(&from)).cloned();
    let src = match src {
        Some(s) if s.as_object().is_none_or(|o| !o.is_empty()) && !s.is_null() => s,
        _ => return Err(usage1(format!("{from} is not staged; set it with set-day first"))),
    };
    let day = tc_mod::copy_day(&src, &to)?;
    ctx.session.stage(day.clone());
    ctx.emit(&day, |_| println!("Staged {to} as a copy of {from}"));
    Ok(())
}

fn timecard_rates(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let form = projects::timecard_form(ctx.wb()?, pid, sid)?;
    if form["editable"] != true {
        return Err(wberr("Timecard is not a draft; rates are listed on drafts only"));
    }
    let first = &form["shifts"][0];
    let rates: Vec<Value> = match first["rate_id_options"].as_array() {
        Some(opts) => opts.iter().filter(|o| !pystr(&o[0]).is_empty())
            .map(|o| json!({"id": o[0], "label": o[1]})).collect(),
        None if !pystr(&first["rate_id"]).is_empty() => vec![json!({"id": first["rate_id"], "label": ""})],
        None => vec![],
    };
    let data = json!({"submission_id": sid, "rates": rates});
    ctx.emit(&data, |d| {
        table(&["Id", "Label"], arr(&d["rates"]).iter().map(|r| vec![c(&r["id"]), c(&r["label"])]).collect());
        if arr(&d["rates"]).len() > 1 {
            println!("Pick one per day with `timecard set-day DATE ... --rate <id or part of label>`, e.g. --rate prep");
        } else {
            println!("Only one rate on this deal; --rate is optional.");
        }
    });
    Ok(())
}

fn timecard_staged(ctx: &mut Ctx) -> Result<()> {
    let data = json!({"submission_id": ctx.session.get("submission_id"), "week_ending": ctx.session.get("week_ending"),
                      "staged": ctx.session.staged()});
    ctx.emit(&data, |d| {
        if arr(&d["staged"]).is_empty() {
            println!("Nothing staged.");
            return;
        }
        table(
            &["Date", "Start", "End", "Meals", "Clock h", "Rate"],
            arr(&d["staged"]).iter()
                .map(|x| {
                    let s = &x["summary"];
                    vec![c(&x["date"]),
                         s.get("start").map(c).unwrap_or_else(|| "clear".into()),
                         s.get("end").map(c).unwrap_or_default(),
                         arr(&s["meals"]).iter().map(pystr).collect::<Vec<_>>().join(", "),
                         s.get("hours_on_clock").map(c).unwrap_or_default(),
                         x.get("rate").map(c).unwrap_or_default()]
                })
                .collect(),
        );
    });
    Ok(())
}

fn timecard_unstage(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let date = arg_str(m, "date").filter(|d| !d.is_empty());
    ctx.session.unstage(date);
    let which = date.unwrap_or("all").to_string();
    ctx.emit(&json!({"unstaged": which}), |_| println!("Unstaged {which}"));
    Ok(())
}

fn timecard_save(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let days = ctx.session.staged();
    if days.is_empty() {
        return Err(usage1("Nothing staged. Use `timecard set-day` or `import crewcall --stage`."));
    }
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Saving the timecard", false)?;
    }
    let payload: Vec<Value> = days.iter().map(|d| {
        let mut p = json!({"date": d["date"], "fields": d["fields"]});
        if let Some(r) = d.get("rate").filter(|r| !r.is_null()) {
            p["rate"] = r.clone();
        }
        p
    }).collect();
    let mut res = writes::fill_timecard(ctx.wb()?, pid, sid, &json!(payload), apply)?;
    if res["applied"] == true {
        let after = projects::timecard(ctx.wb()?, pid, sid)?;
        res["timecard_after"] = after;
        ctx.session.unstage(None);
    }
    ctx.emit(&res, |r| {
        if r["applied"] == true {
            let a = &r["timecard_after"];
            println!("Saved draft. Wrapbook now shows gross {} ({}).", money_v(&a["gross"]), pystr(&a["status"]));
            for f in arr(&r["flash"]) {
                println!("  {}", pystr(f));
            }
        } else {
            println!("Dry run: PATCH {} would send:", pystr(&r["form_action"]));
            for kv in arr(&r["form_data"]) {
                let k = kv[0].as_str().unwrap_or("");
                if k.contains("detail_attributes") || k.ends_with("[date]") || k.ends_with("[_dirty]") {
                    println!("  {k} = {}", py_repr_value(&kv[1]));
                }
            }
            for rt in arr(&r["rates"]) {
                println!("  rate {}: {} ({})", pystr(&rt["date"]), pystr(&rt["rate_id"]), pystr(&rt["label"]));
            }
            for w in arr(&r["warnings"]) {
                println!("! {}", w.as_str().unwrap_or(""));
            }
            println!("Add --apply to save the draft in Wrapbook.");
        }
    });
    Ok(())
}

fn timecard_submit(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let confirm = ctx.apply(arg_flag(m, "confirm"));
    if confirm {
        ctx.require_writes("Submitting the timecard", true)?;
    }
    let res = writes::discover_submit(ctx.wb()?, pid, sid, confirm)?;
    ctx.emit(&res, |r| {
        if r["submitted"] == true {
            println!("Submitted. Now at {}", pystr(&r["after_url"]));
            return;
        }
        if arr(&r["submit_buttons"]).is_empty() {
            println!("No Submit control on this timecard. It needs saved entries and must still be a draft.");
            return;
        }
        println!("Would click: {}", arr(&r["submit_buttons"]).iter().map(|b| pystr(&b["text"])).collect::<Vec<_>>().join(", "));
        for t in arr(&r["attestation_text"]) {
            println!("Would tick: {}", pystr(t));
        }
        println!("Re-run with --confirm to submit.");
    });
    Ok(())
}

// ── kit / allowances ─────────────────────────────────────────────────────

fn kit_add(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let files = arg_many(m, "files");
    let k = kit::build_kit(
        arg_str(m, "date").unwrap(),
        arg_f64(m, "daily").unwrap(),
        arg_f64(m, "units").unwrap_or(1.0),
        arg_str(m, "items"),
        arg_str(m, "items_file"),
        &files,
    )?;
    let apply = ctx.apply(arg_flag(m, "apply"));
    if apply {
        ctx.require_writes("Adding a kit/box fee", false)?;
    }
    let cached = if ctx.session.get_i64("submission_id") == Some(sid) {
        ctx.session.get_str("week_start").filter(|s| !s.is_empty()).map(str::to_string)
    } else {
        None
    };
    let wb = ctx.wb()?;
    let week_start = match cached {
        Some(w) => w,
        None => projects::timecard_form(wb, pid, sid)?["week_start"].as_str().unwrap_or("").to_string(),
    };
    if week_start.is_empty() {
        bail!("WrapbookError", "Timecard is not an editable draft; kit fees can only be added to drafts");
    }
    let mut res = writes::add_kit_rental(
        wb, pid, sid, &week_start,
        k["date"].as_str().unwrap_or(""),
        k["units"].as_f64().unwrap_or(1.0),
        k["unit_amount"].as_f64().unwrap_or(0.0),
        k["notes"].as_str().unwrap_or(""),
        &files.iter().map(|f| abspath(f)).collect::<Vec<_>>(),
        apply,
    )?;
    res["kit"] = k.clone();
    ctx.emit(&res, |r| {
        if r["applied"] == true {
            println!("Saved kit/box fee {} on {}.", money_v(&k["total"]), pystr(&k["date"]));
        } else {
            let n = arr(&k["files"]).len();
            println!(
                "Dry run: kit/box fee {} × {} = {} on {}{}. Add --apply to save.",
                fmt_g(k["units"].as_f64().unwrap_or(0.0)), money_v(&k["unit_amount"]), money_v(&k["total"]), pystr(&k["date"]),
                if n > 0 { format!(" with {n} attachment(s)") } else { String::new() }
            );
        }
    });
    Ok(())
}

fn kit_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let wb = ctx.wb()?;
    let tc = projects::timecard(wb, pid, sid)?;
    let mut out: Vec<Value> = vec![];
    for a in arr(&tc["allowances"]) {
        let ty = a["type"].as_str().unwrap_or("");
        let href = a["href"].as_str().unwrap_or("");
        if !ty.is_empty() && ty.to_lowercase().contains("kit") && !href.is_empty() {
            let last = href.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            let kid: i64 = last.parse().map_err(|_| err!("ValueError", "invalid literal for int() with base 10: {}", py_repr(last)))?;
            out.push(projects::kit_rental(wb, pid, kid)?);
        }
    }
    ctx.emit(&json!(out), |d| {
        if arr(d).is_empty() {
            println!("No kit/box fees on this timecard.");
        }
        for k in arr(d) {
            println!("#{}  {}  {}  {}  payment {}", pystr(&k["kit_id"]), pystr(&k["date"]), money_v(&k["total"]),
                     pystr(&k["status"]), pystr(&k["payment"]));
            if let Some(items) = k["items"].as_str().filter(|s| !s.is_empty()) {
                println!("    {}", items.replace('\n', "\n    "));
            }
        }
    });
    Ok(())
}

fn allowance_types(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let data = projects::timecard_form(ctx.wb()?, pid, sid)?;
    if data["editable"] != true {
        return Err(wberr("Timecard is not a draft; allowance types are listed on drafts only"));
    }
    ctx.emit(&data["allowance_types"], |d| {
        table(&["Type", "Kind", "Taxable"],
              arr(d).iter().map(|t| vec![c(&t["label"]), c(&t["kind"]), c(&t["taxable"])]).collect())
    });
    Ok(())
}

// ── status ───────────────────────────────────────────────────────────────

fn status_submissions(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let wb = ctx.wb()?;
    let ids: Vec<(i64, Value)> = match arg_i64(m, "project_id").filter(|p| *p != 0) {
        Some(p) => vec![(p, Value::Null)],
        None => {
            let l = projects::list_projects(wb, false)?;
            arr(&l["current"]).iter().map(|p| (p["id"].as_i64().unwrap_or(0), p["name"].clone())).collect()
        }
    };
    let mut out: Vec<Value> = vec![];
    for (pid, name) in ids {
        let d = projects::project_details(wb, pid)?;
        for s in arr(&d["submissions"]) {
            let mut row = Map::new();
            row.insert("project_id".into(), json!(pid));
            row.insert("project".into(), name.clone());
            if let Some(o) = s.as_object() {
                for (k, v) in o {
                    row.insert(k.clone(), v.clone());
                }
            }
            out.push(Value::Object(row));
        }
    }
    ctx.emit(&json!(out), |d| {
        table(
            &["Project", "Timecard", "Week ending", "Gross", "Status", "Payments"],
            arr(d).iter()
                .map(|s| {
                    let p = if s["project"].as_str().is_some_and(|x| !x.is_empty()) { c(&s["project"]) } else { c(&s["project_id"]) };
                    vec![p, c(&s["id"]), c(&s["week_ending"]), money_v(&s["gross"]), c(&s["status"]), c(&s["payments"])]
                })
                .collect(),
        )
    });
    Ok(())
}

fn status_payments(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let max_pages = arg_i64(m, "max_pages").unwrap_or(20).max(0) as usize;
    let data = status::payments(ctx.wb()?, arg_i64(m, "project_id"), max_pages)?;
    ctx.emit(&data, |d| {
        table(
            &["Payment", "Issued", "Project", "Items", "Status", "Net pay"],
            arr(d).iter()
                .map(|p| vec![c(&p["id"]), c(&p["issued"]), c(&p["project"]), c(&p["items"]), c(&p["status"]), money_v(&p["net_pay"])])
                .collect(),
        )
    });
    Ok(())
}

fn status_paystub(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let id = arg_i64(m, "payment_id").unwrap();
    let out = arg_str(m, "output").filter(|o| !o.is_empty()).map(str::to_string).unwrap_or_else(|| format!("paystub-{id}.pdf"));
    let data = status::download_paystub(ctx.wb()?, id, &out)?;
    ctx.emit(&data, |d| println!("Saved {} ({} bytes)", pystr(&d["path"]), comma_int(d["bytes"].as_i64().unwrap_or(0))));
    Ok(())
}

// ── import / export ──────────────────────────────────────────────────────

fn import_crewcall(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let path = arg_str(m, "report_csv").unwrap();
    let stage = arg_flag(m, "stage");
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|e| err!("UnicodeDecodeError", "{e}"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text).replace("\r\n", "\n").replace('\r', "\n");
    let report = importers::parse_crewcall_report(&text)?;
    let (mut days, notes) = importers::crewcall_to_days(&report)?;
    if let Some(r) = arg_str(m, "rate") {
        for d in days.iter_mut() {
            tc_mod::set_rate(d, r)?;
        }
    }
    let week = ctx.session.get("week_start").clone();
    if stage {
        for d in &days {
            ctx.session.stage(d.clone());
        }
    }
    let data = json!({"job": report["job"], "days": days, "notes": notes, "staged": stage, "pinned_week_start": week});
    ctx.emit(&data, |r| {
        println!("Crew Call job: {} ({})", pystr(&r["job"]["name"]), pystr(&r["job"]["company"]));
        table(
            &["Date", "Day", "Start", "End", "Meals", "Clock h"],
            arr(&r["days"]).iter()
                .map(|d| vec![c(&d["date"]), c(&d["source"]), c(&d["summary"]["start"]), c(&d["summary"]["end"]),
                              arr(&d["summary"]["meals"]).iter().map(pystr).collect::<Vec<_>>().join(", "),
                              c(&d["summary"]["hours_on_clock"])])
                .collect(),
        );
        for n in arr(&r["notes"]) {
            println!("- {}", pystr(n));
        }
        println!("{}", if r["staged"] == true { "Staged. Run `timecard save` to preview." } else { "Preview only. Add --stage to stage these days." });
    });
    Ok(())
}

fn import_crewcall_xero(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let path = arg_str(m, "xero_csv").unwrap();
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8(bytes).map_err(|e| err!("UnicodeDecodeError", "{e}"))?;
    let data = importers::parse_crewcall_xero(&text)?;
    ctx.emit(&data, |r| {
        let inv = &r["invoice"];
        println!("Crew Call Xero invoice {} {}", pystr(&inv["number"]), pystr(&inv["reference"]));
        if arr(&r["days"]).is_empty() {
            println!("No day lines.");
        } else {
            table(
                &["Day", "Role", "Call", "Wrap", "Lunch", "OT"],
                arr(&r["days"]).iter()
                    .map(|d| vec![c(&d["label"]), c(&d["role"]), c(&d["call"]), c(&d["wrap"]),
                                  if d["lunch_minutes"].is_null() { String::new() } else { format!("{} min", pystr(&d["lunch_minutes"])) },
                                  arr(&d["overtime"]).iter().map(|o| format!("{}x", pystr(&o["multiplier"]))).collect::<Vec<_>>().join(", ")])
                    .collect(),
            );
        }
        for k in arr(&r["kit"]) {
            println!("Kit: {} x {} on {}", pystr(&k["units"]), money_v(&k["unit_amount"]),
                     arr(&k["dates"]).iter().map(pystr).collect::<Vec<_>>().join(", "));
        }
        for mi in arr(&r["mileage"]) {
            println!("Mileage {}: {} mi{} on {}", c(&mi["label"]), c(&mi["miles"]),
                     if mi["rate_per_mile"].is_null() { String::new() } else { format!(" at ${}/mi", pystr(&mi["rate_per_mile"])) },
                     arr(&mi["dates"]).iter().map(pystr).collect::<Vec<_>>().join(", "));
        }
        for n in arr(&r["notes"]) {
            println!("- {}", pystr(n));
        }
        println!("Preview only: the Xero export has no day dates or meal start/end. Import the job report CSV \
                  (`import crewcall REPORT_CSV --stage`) to stage the days.");
    });
    Ok(())
}

fn export_week(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let sid = ctx.timecard_arg(arg_i64(m, "submission_id"))?;
    let fmt = arg_str(m, "fmt").unwrap_or("csv").to_string();
    let tc = projects::timecard(ctx.wb()?, pid, sid)?;
    let text = status::export_week(&tc, &fmt)?;
    match arg_str(m, "output").filter(|o| !o.is_empty()) {
        Some(out) => {
            std::fs::write(out, &text)?;
            let data = json!({"path": abspath(out), "format": fmt, "days": arr(&tc["days"]).len()});
            ctx.emit(&data, |d| println!("Wrote {}", pystr(&d["path"])));
        }
        None => println!("{text}"),
    }
    Ok(())
}

// ── tax / onboarding / docs ──────────────────────────────────────────────

fn tax_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let mut data = documents::tax_documents(ctx.wb()?)?;
    if let Some(y) = arg_i64(m, "year").filter(|y| *y != 0) {
        let kept: Vec<Value> = arr(&data["year_end"]).iter().filter(|d| d["year"].as_i64() == Some(y)).cloned().collect();
        data["year_end"] = json!(kept);
    }
    ctx.emit(&data, |d| {
        println!("Withholding forms");
        table(&["Form"], arr(&d["withholding"]).iter().map(|w| vec![c(&w["form"])]).collect());
        println!("\nYear-end tax forms");
        table(&["ID", "Year", "Form"], arr(&d["year_end"]).iter().map(|y| vec![c(&y["id"]), c(&y["year"]), c(&y["form"])]).collect());
    });
    Ok(())
}

fn saved_lines(d: &Value) {
    for x in arr(d) {
        println!("Saved {} ({} bytes)", pystr(&x["path"]), comma_int(x["bytes"].as_i64().unwrap_or(0)));
    }
}

fn tax_download(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let ids: Vec<i64> = m.get_many::<i64>("ids").map(|v| v.copied().collect()).unwrap_or_default();
    let out_dir = arg_str(m, "out_dir").unwrap_or("wrapbook-tax").to_string();
    let kind = arg_str(m, "kind").unwrap_or("all").to_string();
    let data = documents::download_tax_documents(ctx.wb()?, &out_dir, arg_i64(m, "year"), &kind, &ids)?;
    ctx.emit(&data, |d| {
        if arr(d).is_empty() {
            println!("No matching tax documents.");
        }
        saved_lines(d);
    });
    Ok(())
}

fn onboarding_status(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let data = documents::onboarding_status(ctx.wb()?, arg_i64(m, "project_id"))?;
    ctx.emit(&data, |d| {
        println!("Account");
        if let Some(acc) = d["account"].as_object() {
            for (k, v) in acc {
                let todo = arr(&d["account_todo"]).iter().any(|t| t.as_str() == Some(k));
                println!("  {} {k}: {}", if todo { "!" } else { " " }, pystr(v));
            }
        }
        println!();
        table(
            &["Project", "Onboarding", "I-9", "Start docs", "Pending signatures"],
            arr(&d["projects"]).iter()
                .map(|p| {
                    let nz = |v: &Value, alt: &Value| if v.as_str().is_some_and(|s| !s.is_empty()) { c(v) } else { c(alt) };
                    vec![nz(&p["project"], &p["project_id"]), nz(&p["onboarding"], &json!("-")), nz(&p["i9"], &json!("-")),
                         arr(&p["startwork"]).len().to_string(),
                         arr(&p["pending_signatures"]).iter().map(pystr).collect::<Vec<_>>().join(", ")]
                })
                .collect(),
        );
        for p in arr(&d["projects"]).iter().filter(|p| p["complete"] != true) {
            let step = p["wizard_step"].as_str().filter(|s| !s.is_empty()).map(|s| format!(" (wizard step: {s})")).unwrap_or_default();
            println!("\nFinish {} in Wrapbook: {}{step}", pystr(&p["project"]), pystr(&p["finish_url"]));
        }
    });
    Ok(())
}

fn docs_list(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let data = documents::project_documents(ctx.wb()?, pid)?;
    ctx.emit(&data, |d| {
        println!("I-9: {}", if d["i9"].is_null() { "-".to_string() } else { pystr(&d["i9"]["status"]) });
        table(
            &["Document", "Your signature", "Company signature"],
            arr(&d["startwork"]).iter().map(|s| vec![c(&s["document"]), c(&s["your_signature"]), c(&s["company_signature"])]).collect(),
        );
        for s in arr(&d["shared"]) {
            println!("Shared: {} ({})", pystr(&s["name"]), pystr(&s["description"]));
        }
    });
    Ok(())
}

fn docs_download(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let pid = ctx.project_arg(arg_i64(m, "project_id"))?;
    let out_dir = arg_str(m, "out_dir").unwrap_or("wrapbook-docs").to_string();
    let data = documents::download_project_documents(ctx.wb()?, pid, &out_dir)?;
    ctx.emit(&data, |d| {
        saved_lines(d);
        if arr(d).is_empty() {
            println!("No downloadable documents.");
        }
    });
    Ok(())
}

// ── config ───────────────────────────────────────────────────────────────

fn config_show(ctx: &mut Ctx) -> Result<()> {
    let mut data = Map::new();
    for (k, v) in &ctx.session.data {
        if k != "staged" {
            data.insert(k.clone(), v.clone());
        }
    }
    data.insert("staged_days".into(), json!(ctx.session.staged().len()));
    data.insert("session_file".into(), json!(ctx.session.path.to_string_lossy()));
    ctx.emit(&Value::Object(data), |d| {
        if let Some(o) = d.as_object() {
            for (k, v) in o {
                println!("{k}: {}", py_str_value(v));
            }
        }
    });
    Ok(())
}

fn config_set(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    let key = arg_str(m, "key").unwrap().to_string();
    let value = arg_str(m, "value").unwrap().to_string();
    ctx.session.set_config(&key, json!(value == "true"));
    ctx.emit(&json!({ key.clone(): value == "true" }), |_| println!("{key} = {value}"));
    Ok(())
}
