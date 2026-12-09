//! Terminal login: the user types email, password and authenticator code into their own terminal;
//! this module passes them only into Wrapbook's own Auth0 login form in the local dedicated Chrome.
//!
//! Secrets live in [`Zeroizing`] strings, are never logged, and never appear in errors or JSON
//! (only screen names do). Nothing is stored.

use super::screen::{self, Screen, Snapshot};
use crate::backend::{self, BASE, Tab, Wrapbook};
use crate::error::{Result, WbError};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

const MAX_ITERATIONS: usize = 60;
const MAX_PASSWORD_TRIES: u32 = 2;
const MAX_CODE_TRIES: u32 = 3;
const MAX_EMAIL_TRIES: u32 = 2;

/// Where the secrets come from. The CLI uses the controlling terminal; tests inject a fake.
pub trait Credentials {
    fn email(&mut self, retry: bool) -> Result<String>;
    fn password(&mut self, retry: bool) -> Result<Zeroizing<String>>;
    fn code(&mut self, retry: bool) -> Result<Zeroizing<String>>;
    /// A short status line for the user (never contains secrets).
    fn notice(&mut self, msg: &str);
}

pub struct Opts {
    pub timeout: Duration,
    /// Tick "remember this device" / "keep me signed in" where offered.
    pub remember: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub steps: Vec<&'static str>,
    pub remembered: Vec<&'static str>,
}

fn login_err(msg: impl Into<String>) -> WbError {
    WbError::new("LoginError", msg)
}

fn window_hint() -> &'static str {
    "Run `wrapbook-cli auth login` (no --terminal) and log in in the Chrome window instead."
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Id,
    Pw,
    Code,
}

fn kind_of(s: Screen) -> Option<Kind> {
    match s {
        Screen::Identifier => Some(Kind::Id),
        Screen::Password | Screen::IdentifierPassword => Some(Kind::Pw),
        Screen::Otp => Some(Kind::Code),
        _ => None,
    }
}

/// Normalise a typed code: drop spaces and dashes; must be exactly six digits.
pub fn clean_code(raw: &str) -> Option<Zeroizing<String>> {
    let c: Zeroizing<String> = Zeroizing::new(raw.chars().filter(|c| !c.is_whitespace() && *c != '-').collect());
    (c.len() == 6 && c.chars().all(|c| c.is_ascii_digit())).then_some(c)
}

fn snapshot(tab: &mut Tab) -> Result<Snapshot> {
    let v = tab.eval_expr(&format!("({})()", screen::snapshot_js()))?;
    serde_json::from_value(v).map_err(|e| login_err(format!("Unreadable login page snapshot: {e}")))
}

/// Run `js` (a function source taking `arg`), then wait for the page to move on. A page that stays
/// put (e.g. client-side validation) is not an error; the loop reads it again.
fn act(tab: &mut Tab, js: &str, arg: Value) -> Result<()> {
    match tab.act_and_wait_navigation(js, arg, Duration::from_secs(25)) {
        Ok(_) => Ok(()),
        Err(e) if e.message.contains("did not navigate") => {
            tab.sleep(Duration::from_secs(1))?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

fn submit(tab: &mut Tab) -> Result<()> {
    act(tab, &screen::submit_js(), Value::Null)
}

fn push(v: &mut Vec<&'static str>, s: &'static str) {
    if v.last() != Some(&s) {
        v.push(s);
    }
}

/// Drive the login page in `tab` until it leaves the login screens. Does not confirm the session.
pub fn drive(tab: &mut Tab, creds: &mut dyn Credentials, opts: &Opts) -> Result<Outcome> {
    let deadline = Instant::now() + opts.timeout;
    let mut out = Outcome::default();
    let (mut id_tries, mut pw_tries, mut code_tries) = (0u32, 0u32, 0u32);
    let mut pending: Option<Kind> = None;
    let mut unknown = 0;
    for _ in 0..MAX_ITERATIONS {
        if Instant::now() > deadline {
            return Err(login_err(format!("Login did not finish within {} s. {}", opts.timeout.as_secs(), window_hint())));
        }
        let snap = snapshot(tab)?;
        let screen = screen::classify(&snap);
        // A secret we just sent came back to the same kind of screen: Wrapbook did not accept it.
        let rejected = pending.is_some() && pending == kind_of(screen);
        pending = None;
        match screen {
            Screen::LoggedIn => return Ok(out),
            Screen::Transition | Screen::Unknown => {
                unknown += 1;
                if screen == Screen::Unknown && unknown > 3 {
                    return Err(login_err(format!(
                        "Unrecognised Wrapbook login screen at {}. {}",
                        snap.path,
                        window_hint()
                    )));
                }
                if unknown > 12 {
                    return Err(login_err(format!("Stuck on {} while logging in. {}", snap.path, window_hint())));
                }
                tab.sleep(Duration::from_millis(1000))?;
                continue;
            }
            _ => unknown = 0,
        }
        if let Some(name) = screen.step_name() {
            push(&mut out.steps, name);
        }
        match screen {
            Screen::Captcha => {
                return Err(login_err(format!(
                    "Wrapbook is asking for a captcha at {}, which can't be completed from the terminal. {}",
                    snap.path,
                    window_hint()
                )));
            }
            Screen::StartLogin => act(tab, screen::START_LOGIN_JS, Value::Null)?,
            Screen::Identifier | Screen::Password | Screen::IdentifierPassword => {
                let needs_pw = screen != Screen::Identifier;
                let needs_email = screen != Screen::Password;
                if rejected {
                    if needs_pw {
                        pw_tries += 1;
                        if pw_tries >= MAX_PASSWORD_TRIES {
                            return Err(login_err(format!("Wrapbook did not accept the password after {pw_tries} tries.")));
                        }
                        creds.notice("Wrapbook did not accept that email or password. Try again.");
                    } else {
                        id_tries += 1;
                        if id_tries >= MAX_EMAIL_TRIES {
                            return Err(login_err("Wrapbook did not accept the email address."));
                        }
                        creds.notice("Wrapbook did not accept that email address. Try again.");
                    }
                }
                if needs_email {
                    let email = creds.email(rejected)?;
                    tab.fill("input[name=username], input[type=email]", &email)?;
                }
                if needs_pw {
                    let pw = creds.password(rejected)?;
                    tab.fill("input[name=password], input[type=password]", &pw)?;
                }
                if opts.remember {
                    let r = tab.eval_expr(&format!("({})()", screen::set_remember_js(true)))?;
                    if r == Value::Bool(true) {
                        push(&mut out.remembered, screen.step_name().unwrap_or("login"));
                    }
                }
                pending = Some(if needs_pw { Kind::Pw } else { Kind::Id });
                submit(tab)?;
            }
            Screen::Webauthn => {
                let i = screen::pick_try_another(&snap.items).ok_or_else(|| {
                    login_err(format!("Wrapbook asked for biometrics at {} with no other method offered. {}", snap.path, window_hint()))
                })?;
                act(tab, &screen::pick_js(), json!(i))?;
            }
            Screen::MfaOptions => {
                let i = screen::pick_authenticator(&snap.items).ok_or_else(|| {
                    login_err(format!("No authenticator-app option is offered at {}. {}", snap.path, window_hint()))
                })?;
                act(tab, &screen::pick_js(), json!(i))?;
            }
            Screen::Otp => {
                if rejected {
                    code_tries += 1;
                    if code_tries >= MAX_CODE_TRIES {
                        return Err(login_err(format!("Wrapbook did not accept the code after {code_tries} tries.")));
                    }
                    creds.notice("Wrapbook did not accept that code. Try again with a fresh one.");
                }
                let mut code = None;
                for _ in 0..3 {
                    let raw = creds.code(rejected)?;
                    if let Some(c) = clean_code(&raw) {
                        code = Some(c);
                        break;
                    }
                    creds.notice("The code must be 6 digits.");
                }
                let code = code.ok_or_else(|| login_err("No valid 6-digit code entered."))?;
                tab.fill("input[name=code], input[autocomplete=one-time-code]", &code)?;
                let r = tab.eval_expr(&format!("({})()", screen::set_remember_js(opts.remember)))?;
                if opts.remember && r == Value::Bool(true) {
                    push(&mut out.remembered, "otp");
                }
                pending = Some(Kind::Code);
                submit(tab)?;
            }
            Screen::LoggedIn | Screen::Transition | Screen::Unknown => unreachable!(),
        }
    }
    Err(login_err(format!("Login took too many steps. {}", window_hint())))
}

// ── Terminal credentials ────────────────────────────────────────────────

pub struct TtyCreds {
    input: BufReader<std::fs::File>,
    output: std::fs::File,
    preset_email: Option<String>,
}

fn open_tty(read: bool) -> std::io::Result<std::fs::File> {
    let path = if cfg!(windows) { if read { "CONIN$" } else { "CONOUT$" } } else { "/dev/tty" };
    std::fs::OpenOptions::new().read(read).write(!read).open(path)
}

impl TtyCreds {
    pub fn open(preset_email: Option<String>) -> Result<TtyCreds> {
        let no_tty = |_| login_err("`auth login --terminal` needs a terminal to type into (no controlling TTY found). Run it from an interactive shell or SSH session.");
        Ok(TtyCreds { input: BufReader::new(open_tty(true).map_err(no_tty)?), output: open_tty(false).map_err(no_tty)?, preset_email })
    }

    fn say(&mut self, text: &str) {
        let _ = write!(self.output, "{text}");
        let _ = self.output.flush();
    }

    fn hidden(&mut self, prompt: &str) -> Result<Zeroizing<String>> {
        self.say(prompt);
        let r = rpassword::read_password();
        self.say("\n");
        r.map(Zeroizing::new).map_err(|e| login_err(format!("Could not read from the terminal: {e}")))
    }
}

impl Credentials for TtyCreds {
    fn email(&mut self, retry: bool) -> Result<String> {
        if !retry && let Some(e) = self.preset_email.clone() {
            return Ok(e);
        }
        self.say("Wrapbook email: ");
        let mut line = String::new();
        self.input.read_line(&mut line)?;
        let e = line.trim().to_string();
        if e.is_empty() {
            return Err(login_err("No email entered."));
        }
        Ok(e)
    }
    fn password(&mut self, _retry: bool) -> Result<Zeroizing<String>> {
        let p = self.hidden("Wrapbook password (hidden): ")?;
        if p.is_empty() {
            return Err(login_err("No password entered."));
        }
        Ok(p)
    }
    fn code(&mut self, _retry: bool) -> Result<Zeroizing<String>> {
        self.hidden("6-digit authenticator code (hidden): ")
    }
    fn notice(&mut self, msg: &str) {
        self.say(&format!("{msg}\n"));
    }
}

// ── Orchestration ───────────────────────────────────────────────────────

/// `WRAPBOOK_LOGIN_TEST_BASE` points the flow at a local fake Auth0 (tests only).
fn test_base() -> Option<String> {
    std::env::var("WRAPBOOK_LOGIN_TEST_BASE").ok().filter(|s| !s.is_empty())
}

/// The whole `auth login --terminal` flow on the real dedicated Chrome.
pub fn login(creds: &mut dyn Credentials, display: Option<&str>, opts: &Opts) -> Result<Value> {
    if backend::cdp_version(Duration::from_secs(2)).is_none() {
        let has_display = display.is_some()
            || super::display().is_some()
            || !cfg!(target_os = "linux");
        if !has_display {
            return Err(login_err(
                "Chrome needs a display (headless is blocked by Wrapbook). Start a virtual one, e.g. `Xvfb :99 &`, \
                 and pass `--display :99` (or set WRAPBOOK_DISPLAY). Keep it running: Chrome closes with it.",
            ));
        }
        backend::start_browser(false, display, Duration::from_secs(20))?;
    }
    let mut wb = Wrapbook::connect()?;
    if test_base().is_none() {
        match wb.status() {
            Ok(_) => return Ok(json!({"logged_in": true, "already": true, "method": "terminal", "steps": []})),
            Err(e) if e.kind == "AuthError" => {}
            Err(e) => return Err(e),
        }
    }
    let start = format!("{}/u/projects", test_base().unwrap_or_else(|| BASE.to_string()));
    let outcome = {
        let mut tab = wb.tab_any(&start, Duration::from_secs(60))?;
        drive(&mut tab, creds, opts)?
    };
    if test_base().is_none() {
        wb.status().map_err(|e| {
            if e.kind == "AuthError" { login_err("Wrapbook did not confirm the login after the last step.") } else { e }
        })?;
    }
    Ok(json!({"logged_in": true, "method": "terminal", "steps": outcome.steps, "remembered": outcome.remembered}))
}
