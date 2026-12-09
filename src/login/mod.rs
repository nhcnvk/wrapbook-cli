//! Browser login for the MCP `login` / `login_status` tools.
//!
//! The Wrapbook login (password + MFA) always happens in the dedicated Chrome, typed by the human.
//! Nothing here accepts or stores a password or code. [`start`] is the single place that decides
//! *how* the human gets to the login page: today it opens a Chrome window on a display; a one-time
//! login link can replace [`start`] without touching the MCP tool plumbing.

use crate::backend::{self, Wrapbook};
use crate::error::Result;
use serde_json::{Value, json};
use std::time::Duration;

/// Where the login window shows up: `WRAPBOOK_DISPLAY`, else `DISPLAY`, if any.
pub fn display() -> Option<String> {
    ["WRAPBOOK_DISPLAY", "DISPLAY"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

/// Is the browser up, and is its Wrapbook session logged in? Reuses `wb` (the warm connection) when given.
pub fn status(wb: &mut Option<Wrapbook>) -> Result<Value> {
    let cdp = backend::cdp_url();
    let Some(info) = backend::cdp_version(Duration::from_secs(2)) else {
        *wb = None;
        return Ok(json!({"browser_running": false, "logged_in": false, "cdp": cdp}));
    };
    if wb.is_none() {
        *wb = Some(Wrapbook::connect()?);
    }
    match wb.as_mut().expect("connected above").status() {
        Ok(_) => Ok(json!({"browser_running": true, "logged_in": true, "cdp": cdp, "browser": info["Browser"]})),
        Err(e) if e.kind == "AuthError" => {
            Ok(json!({"browser_running": true, "logged_in": false, "cdp": cdp, "browser": info["Browser"]}))
        }
        Err(e) => {
            *wb = None;
            Err(e)
        }
    }
}

/// Start the browser if needed and open the login window for the human. Returns the tool result.
pub fn start(wb: &mut Option<Wrapbook>) -> Result<Value> {
    let current = status(wb)?;
    if current["logged_in"] == true {
        return Ok(json!({"logged_in": true, "message": "Already logged in to Wrapbook."}));
    }
    let shown_on = display();
    if current["browser_running"] == true {
        backend::open_login_window()?;
    } else {
        // `start_browser` opens the Wrapbook page itself.
        backend::start_browser(false, std::env::var("WRAPBOOK_DISPLAY").ok().filter(|v| !v.is_empty()).as_deref(), Duration::from_secs(20))?;
    }
    let on = shown_on.unwrap_or_else(|| "this machine".to_string());
    Ok(json!({
        "logged_in": false,
        "message": format!("A Wrapbook login window is open on {on}; log in there, then call login_status."),
    }))
}
