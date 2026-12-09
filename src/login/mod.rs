//! Browser login for the MCP `login` / `login_status` tools.
//!
//! The Wrapbook login (password + MFA) always happens in the dedicated Chrome, typed by the human.
//! Nothing here accepts or stores a password or code. [`start`] is the single place that decides
//! *how* the human gets to the login: a Chrome window when a display exists, otherwise a pointer to
//! `wrapbook-cli auth login --terminal`, where they type the credentials themselves.

pub mod screen;
pub mod terminal;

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

/// This machine's name, for telling the user where to run `auth login --terminal`.
pub fn hostname() -> String {
    for k in ["HOSTNAME", "COMPUTERNAME"] {
        if let Some(v) = std::env::var(k).ok().filter(|v| !v.is_empty()) {
            return v;
        }
    }
    if let Ok(s) = std::fs::read_to_string("/etc/hostname") {
        let s = s.trim();
        if !s.is_empty() {
            return s.to_string();
        }
    }
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this machine".to_string())
}

#[derive(Debug, PartialEq, Eq)]
pub enum LoginPlan {
    /// Open (or start) the Chrome login window.
    Window,
    /// No display to show a window on: the owner must use the terminal flow.
    TerminalOnly,
}

/// Decide how the `login` tool helps. A running Chrome already has its own display, so a window can be
/// opened in it; otherwise a display must be configured (macOS and Windows always have one).
pub fn plan(display: Option<&str>, os: &str, browser_running: bool) -> LoginPlan {
    if browser_running || display.is_some() || os == "macos" || os == "windows" {
        LoginPlan::Window
    } else {
        LoginPlan::TerminalOnly
    }
}

pub fn terminal_message(host: &str) -> String {
    format!(
        "Run `wrapbook-cli auth login --terminal` on {host} and enter your Wrapbook email, password and \
         authenticator code there, then call login_status."
    )
}

/// Start the browser if needed and open the login window for the human, or point them at the terminal
/// flow when there is no display. Returns the tool result. Never accepts or touches credentials.
pub fn start(wb: &mut Option<Wrapbook>) -> Result<Value> {
    let current = status(wb)?;
    if current["logged_in"] == true {
        return Ok(json!({"logged_in": true, "message": "Already logged in to Wrapbook."}));
    }
    let host = hostname();
    let shown_on = display();
    let running = current["browser_running"] == true;
    if plan(shown_on.as_deref(), std::env::consts::OS, running) == LoginPlan::TerminalOnly {
        return Ok(json!({"logged_in": false, "message": terminal_message(&host)}));
    }
    if running {
        backend::open_login_window()?;
    } else {
        // `start_browser` opens the Wrapbook page itself.
        backend::start_browser(false, std::env::var("WRAPBOOK_DISPLAY").ok().filter(|v| !v.is_empty()).as_deref(), Duration::from_secs(20))?;
    }
    let on = shown_on.unwrap_or_else(|| host.clone());
    Ok(json!({
        "logged_in": false,
        "message": format!(
            "A Wrapbook login window is open on {on}; log in there, then call login_status. Or log in from a terminal: \
             run `wrapbook-cli auth login --terminal` on {host}."
        ),
    }))
}

/// Log out of Wrapbook (and so Auth0) through the logout control Wrapbook's own page offers,
/// then confirm with the logged-in check. Doesn't touch any remembered-device setting itself.
pub fn logout() -> Result<Value> {
    let mut wb = Wrapbook::connect().map_err(|e| {
        if e.kind == "BrowserNotRunning" {
            crate::error::WbError::new(
                "BrowserNotRunning",
                "The Wrapbook Chrome isn't running, so there is no open session to end. Start it with \
                 `wrapbook-cli browser start`, then run `auth logout`.",
            )
        } else {
            e
        }
    })?;
    match wb.status() {
        Ok(_) => {}
        Err(e) if e.kind == "AuthError" => return Ok(json!({"logged_out": true, "was_logged_in": false})),
        Err(e) => return Err(e),
    }
    {
        let mut tab = wb.tab("/u/projects")?;
        let clicked = tab.eval_expr(
            "(() => { const f = document.querySelector('form[action*=\"/auth/auth0/logout\"]'); \
             if (f) { f.requestSubmit ? f.requestSubmit() : f.submit(); return 'form'; } \
             const a = document.querySelector('a[href*=\"/auth/auth0/logout\"]'); \
             if (a) { a.click(); return 'link'; } return ''; })()",
        )?;
        if clicked.as_str().unwrap_or("").is_empty() {
            let _ = tab.eval_expr("location.assign('/auth/auth0/logout')")?;
        }
        tab.sleep(Duration::from_secs(1))?;
        let _ = tab.wait_network_idle(Duration::from_secs(10));
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        match wb.status() {
            Err(e) if e.kind == "AuthError" => return Ok(json!({"logged_out": true, "was_logged_in": true})),
            Err(e) => return Err(e),
            Ok(_) if std::time::Instant::now() > deadline => {
                return Err(crate::error::WbError::new("LogoutError", "Wrapbook still shows a logged-in session after logging out."));
            }
            Ok(_) => std::thread::sleep(Duration::from_secs(1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_needs_a_display_on_linux_only() {
        assert_eq!(plan(None, "linux", false), LoginPlan::TerminalOnly);
        assert_eq!(plan(Some(":10"), "linux", false), LoginPlan::Window);
        assert_eq!(plan(None, "macos", false), LoginPlan::Window);
        assert_eq!(plan(None, "windows", false), LoginPlan::Window);
        assert_eq!(plan(None, "linux", true), LoginPlan::Window);
    }

    #[test]
    fn terminal_message_names_the_host() {
        let m = terminal_message("box");
        assert!(m.contains("`wrapbook-cli auth login --terminal` on box") && m.contains("login_status"));
    }
}
