//! Interactive mode: one command per line, the pinned project/week in the prompt.

use crate::cli::{GROUPS, VERSION, build, report, run_matches};
use crate::ctx::Ctx;
use crate::error::{Result, WbError};
use crate::session::state_dir;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;

pub fn run(ctx: &mut Ctx) -> Result<()> {
    if ctx.repl {
        return Err(WbError::usage("Already in the REPL"));
    }
    ctx.repl = true;
    let history = state_dir().join("history");
    let mut rl = DefaultEditor::new().map_err(|e| WbError::new("RuntimeError", e.to_string()))?;
    let _ = std::fs::create_dir_all(state_dir());
    let _ = rl.load_history(&history);
    println!("\x1b[1mwrapbook-cli {VERSION}\x1b[0m");
    println!("Type a command (e.g. `project list`), `help`, or `quit`.");
    let base_json = ctx.json;
    loop {
        let mut label = ctx.session.get_str("project_name").unwrap_or("").to_string();
        if let Some(w) = ctx.session.get_str("week_ending") {
            label.push_str(&format!(" · w/e {w}"));
        }
        let prompt = format!(
            "wrapbook{}{} > ",
            if label.is_empty() { String::new() } else { format!(" [{label}]") },
            if ctx.session.staged().is_empty() { "" } else { "*" }
        );
        let line = match rl.readline(&prompt) {
            Ok(l) => l.trim().to_string(),
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => break,
            Err(e) => return Err(WbError::new("RuntimeError", e.to_string())),
        };
        if line.is_empty() {
            continue;
        }
        let _ = rl.add_history_entry(&line);
        if matches!(line.as_str(), "exit" | "quit" | "q") {
            break;
        }
        if line == "help" {
            let w = GROUPS.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
            for (name, about) in GROUPS.iter().filter(|(n, _)| *n != "debug") {
                println!("  {name:w$}  {about}");
            }
            continue;
        }
        let words = match shell_words::split(&line) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("\x1b[31m✗ {e}\x1b[0m");
                continue;
            }
        };
        let args = std::iter::once("wrapbook".to_string()).chain(words);
        match build().try_get_matches_from(args) {
            Ok(m) => {
                ctx.json = base_json || m.get_flag("json");
                if let Err(e) = run_matches(ctx, &m) {
                    report(ctx, &e);
                }
            }
            Err(e) => {
                let _ = e.print();
            }
        }
        if ctx.session.modified && !ctx.dry_run {
            if let Err(e) = ctx.session.save() {
                eprintln!("Warning: save failed: {e}");
            }
        }
    }
    let _ = rl.save_history(&history);
    println!("Bye.");
    ctx.repl = false;
    Ok(())
}
