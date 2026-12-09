//! wrapbook-cli: worker-side CLI for Wrapbook timecards, kit/box fees and payments.
//!
//! Reads come from the live Wrapbook app through a dedicated, logged-in Chrome.
//! Writes are dry runs unless --apply is given, and the timecard submit step also
//! needs --confirm. Until the write path has been checked on a real week, writes
//! are blocked unless `config set writes_verified true` (or
//! WRAPBOOK_ALLOW_UNVERIFIED=1) is set.

use crate::backend;
use crate::commands::MODULES;
use crate::ctx::{Ctx, arg_flag, arg_str, pretty};
use crate::error::{Result, WbError};
use crate::session::Session;
use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Value, json};
use std::ffi::OsString;
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Top-level groups and their help text. Modules add subcommands to these by name.
pub const GROUPS: &[(&str, &str)] = &[
    ("browser", "Manage the dedicated Wrapbook Chrome (CDP on 127.0.0.1:9741)."),
    ("auth", "Login state of the Wrapbook session."),
    ("project", "Projects you're hired on."),
    ("week", "Workweeks you can open a new timecard for."),
    ("timecard", "Show, fill and submit weekly timecards."),
    ("kit", "Kit/box fees (kit rentals)."),
    ("allowance", "Allowance and expense types on a draft timecard."),
    ("status", "Submissions, payments and paystubs."),
    ("import", "Bring hours in from other tools."),
    ("export", "Export what Wrapbook has recorded."),
    ("tax", "Tax documents: W-2/1099 year-end forms and W-4/state/W-9 withholding forms."),
    ("onboarding", "Onboarding status (start paperwork, I-9, account setup). E-signing stays in Wrapbook."),
    ("docs", "Project start paperwork (deal memo, NDA, wage notice) and shared documents."),
    ("earnings", "Paystub detail, yearly totals and accounting exports (read-only)."),
    ("account", "Your Wrapbook account settings (read-only, PII masked)."),
    ("sick-leave", "Paid sick leave: balances, history, and sick time requests."),
    ("notes", "Notes on a timecard (messages to payroll/production)."),
    ("invoice", "Contractor invoices (weekly expense submissions on invoice-based deals)."),
    ("pcard", "Production-issued PCards."),
    ("agent", "Agent (representation) requests."),
    ("invite", "Pending project invites."),
    ("config", "Local CLI settings."),
    ("debug", "Developer tools (parser parity checks)."),
];

fn own_commands() -> Vec<(&'static str, Command)> {
    vec![
        (
            "browser",
            Command::new("start")
                .about("Launch the dedicated Chrome profile used for Wrapbook.")
                .arg(Arg::new("headless").long("headless").action(ArgAction::SetTrue)
                    .help("No window (only works while a login is still valid)"))
                .arg(Arg::new("display").long("display").help("X display for the window (default $DISPLAY or $WRAPBOOK_DISPLAY)")),
        ),
        ("browser", Command::new("status").about("Show whether the dedicated Chrome is reachable.")),
        ("browser", Command::new("stop").about("Close the dedicated Chrome. Your Wrapbook login is kept and comes back at the next start (`auth logout` ends it).")),
        ("auth", Command::new("status").about("Check that the dedicated Chrome is logged in to Wrapbook.")),
        (
            "auth",
            Command::new("login")
                .about("Open the Wrapbook Chrome window and wait while you log in (including MFA).")
                .arg(Arg::new("timeout").long("timeout").value_parser(clap::value_parser!(u64)).default_value("600")
                    .help("Seconds to wait for the login"))
                .arg(Arg::new("display").long("display").help("X display for the window (default $DISPLAY or $WRAPBOOK_DISPLAY)"))
                .arg(Arg::new("no-wait").long("no-wait").action(ArgAction::SetTrue)
                    .help("Open the login window and return without waiting"))
                .arg(Arg::new("terminal").long("terminal").action(ArgAction::SetTrue)
                    .help("Log in by typing email, password and authenticator code in this terminal (for servers and SSH)"))
                .arg(Arg::new("email").long("email").requires("terminal").help("Wrapbook email for --terminal (prompted if omitted)"))
                .arg(Arg::new("no-remember").long("no-remember").action(ArgAction::SetTrue)
                    .help("Don't tick \"remember this device\" / \"keep me signed in\"")),
        ),
        ("auth", Command::new("logout").about("Log out of Wrapbook and Auth0 (ends the remembered login).")),
    ]
}

pub fn build() -> Command {
    let mut subs: Vec<(&'static str, Command)> = own_commands();
    for (commands, _) in MODULES {
        subs.extend(commands());
    }
    let mut root = Command::new("wrapbook-cli")
        .version(VERSION)
        .about("Wrapbook worker CLI: timecards, kit/box fees, payments.\n\nRun with no command to start the interactive REPL.")
        .arg(Arg::new("json").long("json").action(ArgAction::SetTrue).global(true).help("Machine-readable JSON output"))
        .arg(Arg::new("dry-run").long("dry-run").action(ArgAction::SetTrue).global(true)
            .help("Don't save local session state and never write to Wrapbook"))
        .subcommand(Command::new("repl").about("Interactive mode."))
        .subcommand(crate::mcp::command());
    for (name, about) in GROUPS {
        let mut g = Command::new(*name).about(*about).subcommand_required(true).arg_required_else_help(true);
        if *name == "debug" {
            g = g.hide(true);
        }
        let mut any = false;
        for (group, c) in subs.iter() {
            if group == name {
                g = g.subcommand(c.clone());
                any = true;
            }
        }
        if any {
            root = root.subcommand(g);
        }
    }
    root
}

/// Print an error the way the Python CLI did: JSON on stdout with --json, else "Error: ..." on stderr.
pub fn report(ctx: &Ctx, e: &WbError) {
    if ctx.json {
        println!("{}", json!({"error": e.kind, "message": e.message}));
    } else {
        eprintln!("Error: {}", e.message);
    }
}

fn run_own(ctx: &mut Ctx, group: &str, sub: &str, m: &ArgMatches) -> Option<Result<()>> {
    Some(match (group, sub) {
        ("browser", "start") => (|| {
            let res = backend::start_browser(arg_flag(m, "headless"), arg_str(m, "display"), Duration::from_secs(20))?;
            ctx.emit(&res, |r| {
                println!(
                    "Chrome {} ({}) on {}",
                    if r["already_running"] == true { "already running" } else { "started" },
                    r["browser"].as_str().unwrap_or(""),
                    r["cdp"].as_str().unwrap_or("")
                )
            });
            Ok(())
        })(),
        ("browser", "status") => {
            let info = backend::cdp_version(Duration::from_secs(2));
            let data = json!({"running": info.is_some(), "cdp": backend::cdp_url(),
                              "browser": info.as_ref().map(|i| i["Browser"].clone()).unwrap_or(Value::Null),
                              "profile": backend::profile_dir().to_string_lossy()});
            ctx.emit(&data, |d| {
                println!(
                    "{}  {}  {}",
                    if d["running"] == true { "running" } else { "NOT running" },
                    d["cdp"].as_str().unwrap_or(""),
                    d["browser"].as_str().unwrap_or("")
                )
            });
            Ok(())
        }
        ("browser", "stop") => (|| {
            let closed = backend::stop_browser()?;
            let data = json!({"stopped": closed, "was_running": closed, "cdp": backend::cdp_url()});
            ctx.emit(&data, |d| println!("{}", if d["stopped"] == true { "Closed the Wrapbook Chrome; your login is kept and comes back next start. To log out, run `auth logout`." } else { "The Wrapbook Chrome wasn't running." }));
            Ok(())
        })(),
        ("auth", "status") => (|| {
            let res = ctx.wb()?.status()?;
            ctx.emit(&res, |_| println!("Logged in to Wrapbook."));
            Ok(())
        })(),
        ("auth", "login") => auth_login(ctx, m),
        ("auth", "logout") => (|| {
            let res = crate::login::logout()?;
            ctx.emit(&res, |r| println!("{}", if r["was_logged_in"] == true { "Logged out of Wrapbook." } else { "Wasn't logged in." }));
            Ok(())
        })(),
        _ => return None,
    })
}

fn auth_login(ctx: &mut Ctx, m: &ArgMatches) -> Result<()> {
    if arg_flag(m, "terminal") {
        let mut creds = crate::login::terminal::TtyCreds::open(arg_str(m, "email").map(str::to_string))?;
        let opts = crate::login::terminal::Opts {
            timeout: Duration::from_secs(m.get_one::<u64>("timeout").copied().unwrap_or(600)),
            remember: !arg_flag(m, "no-remember"),
        };
        let res = crate::login::terminal::login(&mut creds, arg_str(m, "display"), &opts)?;
        ctx.emit(&res, |r| println!("{}", if r["already"] == true { "Already logged in to Wrapbook." } else { "Logged in to Wrapbook." }));
        return Ok(());
    }
    let timeout = m.get_one::<u64>("timeout").copied().unwrap_or(600);
    let no_wait = arg_flag(m, "no-wait");
    let started = Instant::now();
    if backend::cdp_version(Duration::from_secs(2)).is_none() {
        backend::start_browser(false, arg_str(m, "display"), Duration::from_secs(20.min(timeout.max(1))))?;
    } else {
        let logged_in = backend::Wrapbook::connect().and_then(|mut w| w.status());
        match logged_in {
            Ok(mut res) => {
                res["already"] = json!(true);
                res["waited_s"] = json!(0);
                ctx.emit(&res, |_| println!("Already logged in to Wrapbook."));
                return Ok(());
            }
            Err(e) if is_not_yet(&e) => backend::open_login_window()?,
            Err(e) => return Err(e),
        }
    }
    eprintln!("Log in to Wrapbook in the Chrome window (including MFA). Waiting up to {timeout} s\u{2026}");
    if no_wait {
        let res = json!({"logged_in": false, "waiting": false, "window_opened": true});
        ctx.emit(&res, |_| println!("Login window opened. Run `wrapbook-cli auth login` to wait for the login."));
        return Ok(());
    }
    let limit = Duration::from_secs(timeout);
    loop {
        match backend::Wrapbook::connect().and_then(|mut w| w.status()) {
            Ok(_) => break,
            Err(e) if is_not_yet(&e) => {}
            Err(e) => return Err(e),
        }
        if started.elapsed() >= limit {
            return Err(WbError::new(
                "AuthError",
                format!(
                    "Not logged in after {timeout} s. Finish logging in in the Wrapbook Chrome window, then run \
                     `wrapbook-cli auth login` (or `auth status`) again."
                ),
            ));
        }
        std::thread::sleep(Duration::from_secs(3).min(limit.saturating_sub(started.elapsed()).max(Duration::from_millis(100))));
    }
    let browser = backend::cdp_version(Duration::from_secs(2)).map(|i| i["Browser"].clone()).unwrap_or(Value::Null);
    let res = json!({"logged_in": true, "waited_s": started.elapsed().as_secs(), "browser": browser});
    ctx.emit(&res, |_| println!("Logged in to Wrapbook."));
    Ok(())
}

/// Errors that just mean "not logged in yet" while polling.
fn is_not_yet(e: &WbError) -> bool {
    matches!(e.kind, "AuthError" | "BrowserNotRunning")
}

/// Run one parsed command line.
pub fn run_matches(ctx: &mut Ctx, matches: &ArgMatches) -> Result<()> {
    let Some((group, gm)) = matches.subcommand() else { return Ok(()) };
    if group == "repl" {
        return crate::repl::run(ctx);
    }
    let Some((sub, sm)) = gm.subcommand() else {
        return Err(WbError::usage(format!("`{group}` needs a subcommand")));
    };
    let res = run_own(ctx, group, sub, sm).or_else(|| MODULES.iter().find_map(|(_, dispatch)| dispatch(ctx, group, sub, sm)));
    ctx.disconnect();
    res.unwrap_or_else(|| Err(WbError::usage(format!("Unknown command: {group} {sub}"))))
}

pub fn run(args: Vec<OsString>) -> i32 {
    let matches = match build().try_get_matches_from(args) {
        Ok(m) => m,
        Err(e) => {
            let _ = e.print();
            return e.exit_code();
        }
    };
    if let Some(("mcp", m)) = matches.subcommand() {
        return crate::mcp::run_cli(m);
    }
    let session = Session::load(std::env::var_os("WRAPBOOK_CLI_SESSION").map(Into::into));
    let mut ctx = Ctx::new(matches.get_flag("json"), matches.get_flag("dry-run"), session);
    if matches.subcommand().is_none() {
        return match crate::repl::run(&mut ctx) {
            Ok(()) => 0,
            Err(e) => {
                report(&ctx, &e);
                e.exit_code()
            }
        };
    }
    match run_matches(&mut ctx, &matches) {
        Ok(()) => {
            if !ctx.repl && !ctx.dry_run && ctx.session.modified
                && let Err(e) = ctx.session.save() {
                    eprintln!("Warning: auto-save failed: {e}");
                }
            0
        }
        Err(e) => {
            report(&ctx, &e);
            e.exit_code()
        }
    }
}

/// For `--json` output of arbitrary values (used by the REPL `help`).
pub fn print_json(v: &Value) {
    println!("{}", pretty(v));
}
