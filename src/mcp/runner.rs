//! Runs CLI commands in-process for the MCP server, against one warm Chrome connection.
//!
//! Every tool call becomes one or more ordinary CLI command lines (`["timecard", "show", ...]`) that are
//! parsed with the real clap tree and dispatched through [`crate::cli::run_matches`], so the MCP server
//! and the CLI share exactly one implementation (and one set of gates). Output is captured as JSON
//! instead of printed.
//!
//! - Reads run with the global dry-run (they can never write and never touch local state).
//! - Writes run in a throwaway in-memory [`Session`] (nothing is ever saved to disk). Its `config` is empty;
//!   the write gates still read `writes_verified` / `submit_verified` from the default session file,
//!   read only ([`Session::default_config_true`]). `WRAPBOOK_ALLOW_UNVERIFIED` is ignored.
//! - One [`Wrapbook`] connection (with its anchor tab) is kept between calls and rebuilt on failure.
//! - A mutex serialises all browser work, so two clients never fight over the one Chrome.

use crate::backend::Wrapbook;
use crate::cli;
use crate::ctx::Ctx;
use crate::error::{Result, WbError};
use crate::session::{Session, state_dir};
use serde_json::{Value, json};
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Global `--dry-run`: cannot write, cannot touch local state.
    Read,
    /// Real writes possible (only with the command's own `--apply`/`--confirm`, and only past the gates).
    Write,
}

#[derive(Default)]
pub struct Runner {
    /// The warm browser connection. Holding this lock *is* the browser serialisation.
    conn: Mutex<Option<Wrapbook>>,
}

impl Runner {
    pub fn new() -> Runner {
        Runner::default()
    }

    /// Run `f` with exclusive use of the (possibly empty) warm connection slot.
    pub fn with_browser<T>(&self, f: impl FnOnce(&mut Option<Wrapbook>) -> Result<T>) -> Result<T> {
        let mut slot = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut slot)
    }

    /// Run the command lines in order in one context and return the last command's JSON.
    /// Stops at the first error. Reads are retried once on a fresh connection if a warm one failed.
    pub fn run_steps(&self, mode: Mode, steps: &[Vec<String>]) -> Result<Value> {
        crate::backend::touch_activity();
        self.with_browser(|slot| {
            let warm = health_check(slot);
            let first = run_once(slot, mode, steps);
            match first {
                Err(e) if mode == Mode::Read && warm && is_connection_trouble(&e) => {
                    *slot = None;
                    run_once(slot, mode, steps)
                }
                other => other,
            }
        })
    }
}

/// Drop a warm connection that no longer answers. True if a warm connection is left.
fn health_check(slot: &mut Option<Wrapbook>) -> bool {
    let Some(wb) = slot.as_mut() else { return false };
    match wb.anchor_eval("() => 1", Value::Null) {
        Ok(_) => true,
        // Not logged in is a state of Wrapbook, not of the connection: keep it.
        Err(e) if e.kind == "AuthError" => true,
        Err(_) => {
            *slot = None;
            false
        }
    }
}

fn is_connection_trouble(e: &WbError) -> bool {
    !matches!(e.kind, "UsageError" | "AuthError" | "BrowserNotRunning" | "ValueError")
}

fn run_once(slot: &mut Option<Wrapbook>, mode: Mode, steps: &[Vec<String>]) -> Result<Value> {
    // A path nobody ever creates: the session is read as empty defaults and never saved.
    let throwaway = state_dir().join("mcp-throwaway").join("session.json");
    let mut ctx = Ctx::new(true, mode == Mode::Read, Session::load(Some(throwaway)));
    ctx.capture_output();
    ctx.env_gate_override = false;
    ctx.keep_connection = true;
    ctx.set_wb(slot.take());
    let mut last = Ok(Value::Null);
    for step in steps {
        last = run_step(&mut ctx, step);
        if last.is_err() {
            break;
        }
    }
    // Keep the connection unless a step failed in a way that may have left it broken.
    if last.as_ref().err().is_none_or(|e| !is_connection_trouble(e)) {
        *slot = ctx.take_wb();
    }
    last
}

fn run_step(ctx: &mut Ctx, step: &[String]) -> Result<Value> {
    let argv = std::iter::once("wrapbook-cli".to_string()).chain(step.iter().cloned());
    let matches = cli::build().try_get_matches_from(argv).map_err(|e| WbError::usage(e.to_string()))?;
    ctx.take_captured();
    cli::run_matches(ctx, &matches)?;
    Ok(ctx.take_captured().pop().unwrap_or_else(|| json!({"ok": true})))
}
