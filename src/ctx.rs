//! Per-invocation context shared by every command: output mode, the local session,
//! the (lazily opened) Chrome connection, and the write gates. Also the output helpers
//! (`emit`, `table`, money/number formatting) that mirror the Python CLI's.

use crate::backend::Wrapbook;
use crate::error::{Result, WbError};
use crate::session::Session;
use clap::ArgMatches;
use serde_json::Value;
use std::cell::RefCell;

pub struct Ctx {
    pub json: bool,
    pub dry_run: bool,
    pub repl: bool,
    pub session: Session,
    /// Honour `WRAPBOOK_ALLOW_UNVERIFIED=1` in [`Ctx::require_writes`]. The MCP server turns this off,
    /// so a remote caller can never be unlocked by an environment variable.
    pub env_gate_override: bool,
    /// Keep the Chrome connection across commands ([`Ctx::disconnect`] becomes a no-op). Used by the MCP server.
    pub keep_connection: bool,
    /// When set, [`Ctx::emit`] stores the JSON instead of printing it (in-process callers such as the MCP server).
    captured: RefCell<Option<Vec<Value>>>,
    wb: Option<Wrapbook>,
}

impl Ctx {
    pub fn new(json: bool, dry_run: bool, session: Session) -> Ctx {
        Ctx {
            json,
            dry_run,
            repl: false,
            session,
            env_gate_override: true,
            keep_connection: false,
            captured: RefCell::new(None),
            wb: None,
        }
    }

    /// Start capturing `emit` output instead of printing it. Implies JSON output.
    pub fn capture_output(&mut self) {
        self.json = true;
        *self.captured.borrow_mut() = Some(Vec::new());
    }

    /// Take what was emitted since [`Ctx::capture_output`] (or the last call).
    pub fn take_captured(&self) -> Vec<Value> {
        self.captured.borrow_mut().as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Hand an existing (warm) Chrome connection to this context.
    pub fn set_wb(&mut self, wb: Option<Wrapbook>) {
        self.wb = wb;
    }

    /// Take the Chrome connection back out, e.g. to keep it warm for the next command.
    pub fn take_wb(&mut self) -> Option<Wrapbook> {
        self.wb.take()
    }

    /// The Chrome connection, opened on first use and reused for the rest of the command.
    pub fn wb(&mut self) -> Result<&mut Wrapbook> {
        if self.wb.is_none() {
            self.wb = Some(Wrapbook::connect()?);
        }
        Ok(self.wb.as_mut().unwrap())
    }

    /// Close the Chrome connection (and its tabs). Called after each command.
    pub fn disconnect(&mut self) {
        if !self.keep_connection {
            self.wb = None;
        }
    }

    /// Print `data` as JSON with `--json`, otherwise call `human` (or print JSON if there's none).
    pub fn emit(&self, data: &Value, human: impl FnOnce(&Value)) {
        if let Some(buf) = self.captured.borrow_mut().as_mut() {
            buf.push(data.clone());
        } else if self.json {
            println!("{}", pretty(data));
        } else {
            human(data);
        }
    }

    /// `apply && !--dry-run` (the global --dry-run always wins).
    pub fn apply(&self, flag: bool) -> bool {
        flag && !self.dry_run
    }

    /// Refuse real writes until enabled. Saves need writes_verified (in this session or the default session file, read only); anything that sends something to
    /// the production (timecard submit, agent requests) also needs submit_verified.
    pub fn require_writes(&self, what: &str, submit: bool) -> Result<()> {
        if self.env_gate_override && std::env::var("WRAPBOOK_ALLOW_UNVERIFIED").as_deref() == Ok("1") {
            return Ok(());
        }
        if !self.session.config_true("writes_verified") && !self.session.default_config_true("writes_verified") {
            return Err(WbError::usage(format!(
                "{what} would write to Wrapbook, but the write path has not been verified on a real week yet. \
                 Re-run without --apply to see the exact form data. Once one real save has been checked in \
                 Wrapbook, run `config set writes_verified true` (or set WRAPBOOK_ALLOW_UNVERIFIED=1 for one run)."
            )));
        }
        if submit && !self.session.config_true("submit_verified") && !self.session.default_config_true("submit_verified") {
            return Err(WbError::usage(format!(
                "{what} sends it to the production, and that step hasn't been checked on a real timecard yet. \
                 Run it without --confirm/--apply to see what would be clicked, then \
                 `config set submit_verified true` once you're happy with it."
            )));
        }
        Ok(())
    }

    /// `--project` or the pinned project.
    pub fn project_arg(&self, given: Option<i64>) -> Result<i64> {
        given.map(Ok).unwrap_or_else(|| self.session.require("project_id"))
    }

    /// The SUBMISSION_ID argument / `--timecard`, or the pinned timecard.
    pub fn timecard_arg(&self, given: Option<i64>) -> Result<i64> {
        given.map(Ok).unwrap_or_else(|| self.session.require("submission_id"))
    }
}

// ── arg helpers (clap builder) ───────────────────────────────────────────

pub fn arg_i64(m: &ArgMatches, name: &str) -> Option<i64> {
    m.get_one::<i64>(name).copied()
}

pub fn arg_f64(m: &ArgMatches, name: &str) -> Option<f64> {
    m.get_one::<f64>(name).copied()
}

pub fn arg_str<'a>(m: &'a ArgMatches, name: &str) -> Option<&'a str> {
    m.get_one::<String>(name).map(String::as_str)
}

pub fn arg_flag(m: &ArgMatches, name: &str) -> bool {
    m.get_flag(name)
}

pub fn arg_many(m: &ArgMatches, name: &str) -> Vec<String> {
    m.get_many::<String>(name).map(|v| v.cloned().collect()).unwrap_or_default()
}

// ── output helpers ───────────────────────────────────────────────────────

/// Pretty JSON, 2-space indent (as Python's `json.dumps(indent=2)`).
pub fn pretty(v: &Value) -> String {
    ascii_escape(&serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string()))
}

/// Escape non-ASCII as `\uXXXX` (surrogate pairs above the BMP), like Python's `ensure_ascii`.
/// Safe on serialized JSON: non-ASCII can only occur inside strings.
pub fn ascii_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for u in ch.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{:04x}", u));
            }
        }
    }
    out
}

/// Python `str(x)` of a JSON value: None -> "None", 1.0 -> "1.0", true -> "True", strings as-is.
pub fn pystr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|_| n.is_f64()) { pyfloat(f) } else { n.to_string() }
        }
        other => other.to_string(),
    }
}

/// A table cell: like [`pystr`] but None -> "".
pub fn cell(v: &Value) -> String {
    if v.is_null() { String::new() } else { pystr(v) }
}

/// Python `repr(float)`-ish: 1.0 -> "1.0", 2.5 -> "2.5".
pub fn pyfloat(f: f64) -> String {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 1e16 { format!("{f:.1}") } else { format!("{f}") }
}

/// Python `f"{x:g}"` for everyday values (integers without ".0", otherwise up to 6 significant digits).
pub fn fmt_g(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e16 {
        return format!("{}", f as i64);
    }
    let digits_before = (f.abs().trunc() as i64).to_string().len();
    let keep = 6usize.saturating_sub(digits_before);
    let s = format!("{:.*}", keep, f);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// `"-"` for None, else `$1,234.56` (Python `f"${v:,.2f}"`).
pub fn money(v: Option<f64>) -> String {
    match v {
        None => "-".into(),
        Some(x) => format!("${}", comma2(x)),
    }
}

/// Money from a JSON value (null/non-number -> "-").
pub fn money_v(v: &Value) -> String {
    money(v.as_f64())
}

/// `f"{x:,.2f}"`
pub fn comma2(x: f64) -> String {
    let s = format!("{:.2}", x.abs());
    let (int, frac) = s.split_once('.').unwrap();
    let mut out = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    format!("{}{out}.{frac}", if x < 0.0 && s != "0.00" { "-" } else { "" })
}

/// `f"{n:,}"` for integers.
pub fn comma_int(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// Left-aligned text table with a dashed rule under the headers.
pub fn table(headers: &[&str], rows: Vec<Vec<String>>) {
    let widths: Vec<usize> = headers
        .iter()
        .enumerate()
        .map(|(i, h)| rows.iter().map(|r| r.get(i).map(|c| c.chars().count()).unwrap_or(0)).max().unwrap_or(0).max(h.chars().count()))
        .collect();
    let pad = |s: &str, w: usize| format!("{s}{}", " ".repeat(w.saturating_sub(s.chars().count())));
    let line = |cells: Vec<String>| cells.join("  ");
    println!("{}", line(headers.iter().zip(&widths).map(|(h, w)| pad(h, *w)).collect()));
    println!("{}", line(widths.iter().map(|w| "-".repeat(*w)).collect()));
    for r in &rows {
        println!(
            "{}",
            line(widths.iter().enumerate().map(|(i, w)| pad(r.get(i).map(String::as_str).unwrap_or(""), *w)).collect())
        );
    }
}
