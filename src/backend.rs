//! Backend: the real Wrapbook web app, driven through a dedicated Chrome over CDP.
//!
//! Wrapbook has no public API. The worker UI is Rails + Hotwire behind Cloudflare
//! bot management, and Auth0 forces MFA on every new login, so plain HTTP clients
//! can't hold a session. Instead the user logs in once in a dedicated Chrome
//! profile, and this module talks to that Chrome:
//!
//! - reads are same-origin fetch() calls made inside a logged-in tab this connection owns;
//! - writes fill Wrapbook's real form in a tab ([`Tab`]), so Wrapbook's own JavaScript
//!   (flatpickr, Stimulus dirty tracking, Active Storage uploads) runs as it would
//!   for a person. A dry run reads back the exact FormData and closes the tab.

use crate::cdp::{self, Cdp, is_event};
use crate::error::{Result, WbError, wb};
use base64::Engine;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const BASE: &str = "https://app.wrapbook.com";

pub const LOGIN_HINT: &str = "Wrapbook session is not logged in. Run `wrapbook-cli auth login`, log in (with MFA) \
in the Wrapbook Chrome window it opens, then retry.";

pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);

pub fn cdp_url() -> String {
    std::env::var("WRAPBOOK_CDP_URL").unwrap_or_else(|_| "http://127.0.0.1:9741".into())
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| if cfg!(windows) { std::env::var_os("USERPROFILE") } else { None })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Default Chrome profile dir for `os` (a `std::env::consts::OS` value). Linux keeps `~/.config/wrapbook-chrome`.
pub fn default_profile_dir(os: &str, home: &std::path::Path, env: impl Fn(&str) -> Option<String>) -> PathBuf {
    match os {
        "macos" => home.join("Library").join("Application Support").join("wrapbook-chrome"),
        "windows" => match env("LOCALAPPDATA") {
            Some(l) if !l.is_empty() => PathBuf::from(l).join("wrapbook-chrome"),
            _ => home.join("AppData").join("Local").join("wrapbook-chrome"),
        },
        _ => home.join(".config").join("wrapbook-chrome"),
    }
}

pub fn profile_dir() -> PathBuf {
    std::env::var_os("WRAPBOOK_CHROME_PROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_profile_dir(std::env::consts::OS, &home(), |k| std::env::var(k).ok()))
}

pub fn auth_err() -> WbError {
    WbError::new("AuthError", LOGIN_HINT)
}

// ── Chrome process management ────────────────────────────────────────────

/// Where Chrome may live for `os`, in order of preference. Pure, so tests can check every OS.
pub fn chrome_candidates(os: &str, env: impl Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let nonempty = |k: &str| env(k).filter(|s| !s.is_empty());
    match os {
        "macos" => {
            let apps = [
                "Google Chrome.app/Contents/MacOS/Google Chrome",
                "Chromium.app/Contents/MacOS/Chromium",
            ];
            for a in apps {
                v.push(PathBuf::from("/Applications").join(a));
            }
            if let Some(h) = nonempty("HOME") {
                for a in apps {
                    v.push(PathBuf::from(&h).join("Applications").join(a));
                }
            }
        }
        "windows" => {
            for k in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
                if let Some(d) = nonempty(k) {
                    v.push(PathBuf::from(d).join("Google").join("Chrome").join("Application").join("chrome.exe"));
                }
            }
        }
        _ => {
            let path = env("PATH").unwrap_or_default();
            for name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"] {
                for dir in std::env::split_paths(&path) {
                    v.push(dir.join(name));
                }
            }
            for p in ["/opt/google/chrome/chrome", "/opt/pw-browsers/chromium"] {
                v.push(PathBuf::from(p));
            }
        }
    }
    v
}

pub fn find_chrome() -> Result<String> {
    if let Some(p) = std::env::var_os("WRAPBOOK_CHROME").filter(|s| !s.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p.to_string_lossy().into_owned())
        } else {
            Err(wb(format!("WRAPBOOK_CHROME is set to {} but that is not an existing file.", p.display())))
        };
    }
    let env = |k: &str| std::env::var(k).ok();
    for p in chrome_candidates(std::env::consts::OS, env) {
        if p.exists() {
            return Ok(p.to_string_lossy().into_owned());
        }
    }
    Err(wb("Chrome not found. Install Google Chrome (https://www.google.com/chrome/) \
            or set WRAPBOOK_CHROME to the browser executable."))
}

pub fn cdp_version(timeout: Duration) -> Option<Value> {
    cdp::http_get_json(&cdp_url(), "/json/version", timeout)
}

/// Merge `session.restore_on_startup = 1` ("Continue where you left off") into a Chrome `Preferences`
/// JSON document. That setting makes Chrome restore session cookies, so a Wrapbook login survives
/// closing and restarting the dedicated Chrome. Everything else in the file is kept.
pub fn merge_restore_pref(existing: Option<&str>) -> Result<String> {
    let mut v: Value = match existing.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => serde_json::from_str(t).map_err(|e| wb(format!("Chrome Preferences is not valid JSON: {e}")))?,
        None => json!({}),
    };
    let root = v.as_object_mut().ok_or_else(|| wb("Chrome Preferences is not a JSON object"))?;
    let session = root.entry("session").or_insert_with(|| json!({}));
    if !session.is_object() {
        *session = json!({});
    }
    session["restore_on_startup"] = json!(1);
    Ok(serde_json::to_string(&v)?)
}

/// Write the session-restore preference into the profile. Call only while Chrome is not running
/// (a running Chrome rewrites the file on exit).
pub fn ensure_session_restore(profile: &std::path::Path) -> Result<()> {
    let dir = profile.join("Default");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("Preferences");
    let old = std::fs::read_to_string(&path).ok();
    let new = merge_restore_pref(old.as_deref())?;
    if old.as_deref() != Some(new.as_str()) {
        let tmp = dir.join("Preferences.wrapbook-tmp");
        std::fs::write(&tmp, new)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// Optional hooks for running the dedicated Chrome on demand (both unset by default).
/// `WRAPBOOK_START_CMD`: a shell command run when Chrome isn't up (e.g. start a virtual display,
/// then `wrapbook-cli browser start --display :N`); connecting then waits up to 45 s for it.
/// `WRAPBOOK_ACTIVITY_FILE`: touched on every connection and MCP call, so an external idle check
/// can tell when Wrapbook was last used before stopping the browser.
pub fn touch_activity() {
    let Some(path) = std::env::var_os("WRAPBOOK_ACTIVITY_FILE").filter(|s| !s.is_empty()) else { return };
    let path = PathBuf::from(path);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

fn start_on_demand() -> Option<Value> {
    let cmd = std::env::var("WRAPBOOK_START_CMD").ok().filter(|s| !s.trim().is_empty())?;
    let _ = Command::new("sh").arg("-c").arg(&cmd).stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null()).status();
    let deadline = std::time::Instant::now() + Duration::from_secs(45);
    while std::time::Instant::now() < deadline {
        if let Some(info) = cdp_version(Duration::from_secs(2)) {
            return Some(info);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    None
}

/// Keep the long-running dedicated Chrome small: it only ever shows Wrapbook, so it needs no GPU,
/// background services, sync, on-device models or preloaded UI. About a third less memory.
const SLIM_CHROME_ARGS: &[&str] = &[
    "--disable-gpu",
    "--disable-software-rasterizer",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--disable-default-apps",
    "--disable-breakpad",
    "--no-pings",
    "--disable-domain-reliability",
    "--disable-features=Translate,OptimizationHints,OptimizationGuideModelDownloading,OptimizationHintsFetching,\
OptimizationTargetPrediction,OnDeviceModelService,MediaRouter,DialMediaRouteProvider,InterestFeedContentSuggestions,\
AutofillServerCommunication,BackForwardCache,LensOverlay,HistoryEmbeddings,WebUIOmniboxPopup,\
OmniboxAimPopupWebUIContent,OmniboxPopupWebUIContent,SpareRendererForSitePerProcess,PreloadTopChromeWebUI",
];

/// Launch the dedicated Wrapbook Chrome with CDP, unless it's already up.
pub fn start_browser(headless: bool, display: Option<&str>, wait: Duration) -> Result<Value> {
    if let Some(info) = cdp_version(Duration::from_secs(2)) {
        return Ok(json!({"started": false, "already_running": true, "browser": info["Browser"], "cdp": cdp_url()}));
    }
    let url = cdp_url();
    let port = url.rsplit(':').next().unwrap_or("9741").trim_end_matches('/').to_string();
    let profile = profile_dir();
    std::fs::create_dir_all(&profile)?;
    ensure_session_restore(&profile)?;
    let mut cmd = Command::new(find_chrome()?);
    cmd.arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .arg("--remote-debugging-address=127.0.0.1")
        .args(["--no-first-run", "--no-default-browser-check", "--password-store=basic", "--class=WrapbookChrome", "--restore-last-session"])
        .args(SLIM_CHROME_ARGS);
    if headless {
        cmd.arg("--headless=new");
    } else {
        let disp = display
            .map(str::to_string)
            .or_else(|| std::env::var("DISPLAY").ok().filter(|s| !s.is_empty()))
            .or_else(|| std::env::var("WRAPBOOK_DISPLAY").ok().filter(|s| !s.is_empty()));
        let wb_display = std::env::var("WRAPBOOK_DISPLAY").ok().filter(|s| !s.is_empty());
        let wb_xauth = std::env::var_os("WRAPBOOK_XAUTHORITY").filter(|s| !s.is_empty());
        let mut xauth_set = false;
        match disp {
            Some(d) => {
                // WRAPBOOK_XAUTHORITY goes with WRAPBOOK_DISPLAY (e.g. a VNC display with its own
                // auth file) and is only used when Chrome lands on that display.
                if let (Some(x), true) = (&wb_xauth, wb_display.as_deref() == Some(d.as_str())) {
                    cmd.env("XAUTHORITY", x);
                    xauth_set = true;
                }
                cmd.env("DISPLAY", d);
            }
            None if cfg!(target_os = "linux") => {
                return Err(wb("No X display for the login window. Pass --display (e.g. :10 for an xrdp/VNC \
                               session), set WRAPBOOK_DISPLAY, or use --headless once already logged in."));
            }
            None => {}
        }
        if !xauth_set && std::env::var_os("XAUTHORITY").is_none() {
            cmd.env("XAUTHORITY", home().join(".Xauthority"));
        }
    }
    cmd.arg(format!("{BASE}/u/projects"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map_err(|e| wb(format!("Could not start Chrome: {e}")))?;
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        if let Some(info) = cdp_version(Duration::from_secs(2)) {
            return Ok(json!({"started": true, "headless": headless, "browser": info["Browser"], "cdp": url}));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(wb(format!("Chrome did not open CDP on {url} within {}s", wait.as_secs())))
}

/// Open a foreground Chrome window on the Wrapbook login/projects page. The window is left open.
/// Close the dedicated Chrome (all its windows), which also ends the Wrapbook login: the session
/// cookie only lives in that browser's memory. Returns false if it wasn't running.
pub fn stop_browser() -> Result<bool> {
    let Some(info) = cdp_version(Duration::from_secs(2)) else { return Ok(false) };
    let ws = info["webSocketDebuggerUrl"].as_str().ok_or_else(|| wb("Chrome gave no DevTools websocket URL"))?;
    let mut cdp = Cdp::connect(ws)?;
    // Chrome closes the socket as it exits, so an error here is expected.
    let _ = cdp.call(None, "Browser.close", json!({}), Duration::from_secs(5));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if cdp_version(Duration::from_millis(500)).is_none() {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err(wb("Chrome did not close within 10s"))
}

pub fn open_login_window() -> Result<()> {
    let info = cdp_version(Duration::from_secs(2)).ok_or_else(|| {
        WbError::new("BrowserNotRunning", format!("The dedicated Wrapbook Chrome is not running on {}.", cdp_url()))
    })?;
    let ws = info["webSocketDebuggerUrl"].as_str().ok_or_else(|| wb("Chrome gave no DevTools websocket URL"))?;
    let mut cdp = Cdp::connect(ws)?;
    cdp.call(
        None,
        "Target.createTarget",
        json!({"url": format!("{BASE}/u/projects"), "newWindow": true, "background": false}),
        CALL_TIMEOUT,
    )?;
    Ok(())
}

pub fn is_login_url(url: &str) -> bool {
    url.contains("login.wrapbook.com") || url.trim_end_matches('/').ends_with("/login") || url.contains("/auth/auth0")
}

/// Strip the origin from a Wrapbook URL ("https://app.wrapbook.com/u/x" -> "/u/x").
pub fn rel(url: &str) -> String {
    url.strip_prefix(BASE).unwrap_or(url).to_string()
}

/// Python-style number for form fields: 500.0 -> "500", 42.5 -> "42.5".
pub fn num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// ── Session over CDP ─────────────────────────────────────────────────────

#[derive(Clone)]
struct Target {
    target_id: String,
    sid: String,
}

/// A connection to the dedicated Chrome. Dropping it closes the tabs it opened.
pub struct Wrapbook {
    cdp: Cdp,
    anchor: Option<Target>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum WaitUntil {
    DomContentLoaded,
    Load,
}

fn open_target(cdp: &mut Cdp) -> Result<Target> {
    let r = cdp.call(None, "Target.createTarget", json!({"url": "about:blank", "background": true}), CALL_TIMEOUT)?;
    let target_id = r["targetId"].as_str().ok_or_else(|| wb("createTarget gave no targetId"))?.to_string();
    let a = cdp.call(None, "Target.attachToTarget", json!({"targetId": target_id, "flatten": true}), CALL_TIMEOUT)?;
    let sid = a["sessionId"].as_str().ok_or_else(|| wb("attachToTarget gave no sessionId"))?.to_string();
    for m in ["Page.enable", "Network.enable", "Runtime.enable"] {
        cdp.call(Some(&sid), m, json!({}), CALL_TIMEOUT)?;
    }
    Ok(Target { target_id, sid })
}

fn close_target(cdp: &mut Cdp, t: &Target) {
    let _ = cdp.call(None, "Target.closeTarget", json!({"targetId": t.target_id}), Duration::from_secs(5));
    cdp.forget_session(&t.sid);
}

fn eval_in(cdp: &mut Cdp, sid: &str, expr: &str, timeout: Duration) -> Result<Value> {
    let r = cdp.call(
        Some(sid),
        "Runtime.evaluate",
        json!({"expression": expr, "awaitPromise": true, "returnByValue": true, "userGesture": true}),
        timeout,
    )?;
    if let Some(ex) = r.get("exceptionDetails") {
        let msg = ex["exception"]["description"]
            .as_str()
            .or_else(|| ex["text"].as_str())
            .unwrap_or("JavaScript error");
        return Err(wb(format!("Browser error (JavaScript): {}", msg.lines().next().unwrap_or(msg))));
    }
    Ok(r["result"].get("value").cloned().unwrap_or(Value::Null))
}

/// `(func)(arg)` as an expression. `func` is a JS function source, `arg` its single argument.
pub fn call_expr(func: &str, arg: &Value) -> String {
    format!("({func})({arg})")
}

fn navigate_in(cdp: &mut Cdp, sid: &str, url: &str, until: WaitUntil, timeout: Duration) -> Result<()> {
    cdp.drain(sid);
    let r = cdp.call(Some(sid), "Page.navigate", json!({"url": url}), timeout)?;
    if let Some(e) = r["errorText"].as_str()
        && !e.is_empty() && e != "net::ERR_ABORTED" {
            return Err(wb(format!("Could not open {url}: {e}")));
        }
    let ev = match until {
        WaitUntil::Load => "Page.loadEventFired",
        WaitUntil::DomContentLoaded => "Page.domContentEventFired",
    };
    let sid_s = sid.to_string();
    match cdp.wait_event(|e| is_event(e, &sid_s, ev), timeout)? {
        Some(_) => Ok(()),
        None => Err(wb(format!("Browser error (TimeoutError): {url} did not finish loading within {}s. \
                                Check `browser status`, then retry.", timeout.as_secs()))),
    }
}

impl Wrapbook {
    pub fn connect() -> Result<Wrapbook> {
        touch_activity();
        let info = cdp_version(Duration::from_secs(2)).or_else(start_on_demand).ok_or_else(|| {
            WbError::new(
                "BrowserNotRunning",
                format!(
                    "The dedicated Wrapbook Chrome is not running on {}. Run `wrapbook-cli auth login` to start it and log in.",
                    cdp_url()
                ),
            )
        })?;
        let ws = info["webSocketDebuggerUrl"].as_str().ok_or_else(|| wb("Chrome gave no DevTools websocket URL"))?;
        Ok(Wrapbook { cdp: Cdp::connect(ws)?, anchor: None })
    }

    /// Connect to a Chrome at an explicit DevTools URL (tests with a throwaway Chrome).
    pub fn connect_at(cdp_base: &str) -> Result<Wrapbook> {
        let info = cdp::http_get_json(cdp_base, "/json/version", Duration::from_secs(2))
            .ok_or_else(|| WbError::new("BrowserNotRunning", format!("No Chrome on {cdp_base}.")))?;
        let ws = info["webSocketDebuggerUrl"].as_str().ok_or_else(|| wb("Chrome gave no DevTools websocket URL"))?;
        Ok(Wrapbook { cdp: Cdp::connect(ws)?, anchor: None })
    }

    // Reads ---------------------------------------------------------------

    /// A tab owned by this connection for same-origin reads (never a tab someone else may close).
    fn anchor(&mut self) -> Result<Target> {
        if let Some(a) = &self.anchor {
            return Ok(a.clone());
        }
        let t = open_target(&mut self.cdp)?;
        // A light same-origin page is enough for fetch(); /u/files/uploads is small and always present.
        let res = navigate_in(&mut self.cdp, &t.sid, &format!("{BASE}/u/files/uploads"), WaitUntil::DomContentLoaded, CALL_TIMEOUT)
            .and_then(|_| eval_in(&mut self.cdp, &t.sid, "location.href", CALL_TIMEOUT));
        match res {
            Ok(url) if !is_login_url(url.as_str().unwrap_or("")) => {
                self.anchor = Some(t.clone());
                Ok(t)
            }
            Ok(_) => {
                close_target(&mut self.cdp, &t);
                Err(auth_err())
            }
            Err(e) => {
                close_target(&mut self.cdp, &t);
                Err(e)
            }
        }
    }

    /// Run `(func)(arg)` in the logged-in anchor tab and return its JSON value.
    pub fn anchor_eval(&mut self, func: &str, arg: Value) -> Result<Value> {
        let a = self.anchor()?;
        eval_in(&mut self.cdp, &a.sid, &call_expr(func, &arg), CALL_TIMEOUT)
    }

    /// GET a Wrapbook path as HTML. `frame` sets the Turbo-Frame header (modals, lazy frames).
    pub fn get_html(&mut self, path: &str, frame: Option<&str>) -> Result<String> {
        let mut headers = json!({"Accept": "text/html"});
        if let Some(f) = frame {
            headers["Turbo-Frame"] = json!(f);
        }
        let res = self.anchor_eval(
            "([u, h]) => fetch(u, {headers: h, credentials: 'same-origin'})
                 .then(async r => ({status: r.status, url: r.url, text: await r.text()}))",
            json!([path, headers]),
        )?;
        if is_login_url(res["url"].as_str().unwrap_or("")) {
            return Err(auth_err());
        }
        let status = res["status"].as_u64().unwrap_or(0);
        if status >= 400 {
            return Err(wb(format!("GET {path} -> HTTP {status}")));
        }
        Ok(res["text"].as_str().unwrap_or("").to_string())
    }

    /// GET a Wrapbook path's raw bytes (PDFs).
    pub fn get_bytes(&mut self, path: &str) -> Result<Vec<u8>> {
        let data = self.anchor_eval(
            "u => fetch(u, {credentials: 'same-origin'}).then(async r => {
                 if (!r.ok) throw new Error('HTTP ' + r.status);
                 const b = new Uint8Array(await r.arrayBuffer());
                 let s = ''; for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000));
                 return btoa(s); })",
            json!(path),
        )?;
        base64::engine::general_purpose::STANDARD
            .decode(data.as_str().unwrap_or(""))
            .map_err(|e| wb(format!("Bad download for {path}: {e}")))
    }

    pub fn status(&mut self) -> Result<Value> {
        let a = self.anchor()?;
        let url = eval_in(&mut self.cdp, &a.sid, "location.href", CALL_TIMEOUT)?;
        let html = self.get_html("/u/projects", None)?;
        Ok(json!({"logged_in": true, "anchor_url": url, "projects_page_bytes": html.len()}))
    }

    // Writes --------------------------------------------------------------

    /// Open `path` in a new tab of its own, waiting for "load" plus a best-effort network idle
    /// (busy pages never go idle). The tab closes when the returned [`Tab`] is dropped.
    pub fn tab(&mut self, path: &str) -> Result<Tab<'_>> {
        self.tab_with_timeout(path, Duration::from_secs(60))
    }

    pub fn tab_with_timeout(&mut self, path: &str, timeout: Duration) -> Result<Tab<'_>> {
        let mut tab = self.tab_any(path, timeout)?;
        if is_login_url(&tab.url()?) {
            return Err(auth_err());
        }
        Ok(tab)
    }

    /// Like [`tab_with_timeout`](Self::tab_with_timeout) but accepts landing on a login page
    /// (the terminal login drives that page). `path` may be a full URL.
    pub fn tab_any(&mut self, path: &str, timeout: Duration) -> Result<Tab<'_>> {
        let t = open_target(&mut self.cdp)?;
        let tab = Tab { cdp: &mut self.cdp, target: t };
        let url = if path.starts_with("http") { path.to_string() } else { format!("{BASE}{path}") };
        navigate_in(tab.cdp, &tab.target.sid, &url, WaitUntil::Load, timeout)?;
        let mut tab = tab;
        tab.wait_network_idle(Duration::from_secs(8))?;
        Ok(tab)
    }
}

impl Drop for Wrapbook {
    fn drop(&mut self) {
        if let Some(a) = self.anchor.take() {
            close_target(&mut self.cdp, &a);
        }
    }
}

/// A Wrapbook page open in its own Chrome tab. Selectors are CSS, evaluated with
/// `document.querySelector` (the *first* match) unless the method says otherwise.
pub struct Tab<'a> {
    cdp: &'a mut Cdp,
    target: Target,
}

impl Drop for Tab<'_> {
    fn drop(&mut self) {
        close_target(self.cdp, &self.target);
    }
}

impl Tab<'_> {
    pub fn session_id(&self) -> &str {
        &self.target.sid
    }

    /// Evaluate a JS expression (promises are awaited) and return its JSON value.
    pub fn eval_expr(&mut self, expr: &str) -> Result<Value> {
        eval_in(self.cdp, &self.target.sid, expr, CALL_TIMEOUT)
    }

    /// Like Playwright's `page.evaluate(func, arg)`: `func` is a JS function source taking one argument.
    pub fn eval(&mut self, func: &str, arg: Value) -> Result<Value> {
        self.eval_expr(&call_expr(func, &arg))
    }

    pub fn url(&mut self) -> Result<String> {
        Ok(self.eval_expr("location.href")?.as_str().unwrap_or("").to_string())
    }

    /// Number of elements matching `selector`.
    pub fn count(&mut self, selector: &str) -> Result<usize> {
        let v = self.eval("s => document.querySelectorAll(s).length", json!(selector))?;
        Ok(v.as_u64().unwrap_or(0) as usize)
    }

    /// Value of the first element matching `selector` (`.value`), or None if there is none.
    pub fn input_value(&mut self, selector: &str) -> Result<Option<String>> {
        let v = self.eval("s => { const e = document.querySelector(s); return e ? e.value : null; }", json!(selector))?;
        Ok(v.as_str().map(str::to_string))
    }

    fn require(&mut self, selector: &str) -> Result<()> {
        if self.count(selector)? == 0 {
            return Err(wb(format!("Element not found on the page: {selector}")));
        }
        Ok(())
    }

    /// Like Playwright's `fill`: set the value of an input/textarea, fire input + change, then blur
    /// (Playwright's next action moves focus away, which runs Wrapbook's blur formatters, e.g. "1" -> "1.00").
    pub fn fill(&mut self, selector: &str, value: &str) -> Result<()> {
        self.require(selector)?;
        self.eval(
            "([s, v]) => { const el = document.querySelector(s); el.focus();
               const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype
                 : el.tagName === 'SELECT' ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
               const setter = Object.getOwnPropertyDescriptor(proto, 'value').set;
               setter.call(el, v);
               el.dispatchEvent(new Event('input', {bubbles: true}));
               el.dispatchEvent(new Event('change', {bubbles: true}));
               el.blur();
               el.dispatchEvent(new FocusEvent('blur'));
               el.dispatchEvent(new FocusEvent('focusout', {bubbles: true})); }",
            json!([selector, value]),
        )?;
        Ok(())
    }

    /// Fire a DOM event (e.g. "keyup") on the first match.
    pub fn dispatch_event(&mut self, selector: &str, event: &str) -> Result<()> {
        self.require(selector)?;
        self.eval(
            "([s, t]) => { document.querySelector(s).dispatchEvent(new Event(t, {bubbles: true})); }",
            json!([selector, event]),
        )?;
        Ok(())
    }

    /// Like Playwright's `select_option(value)` on a <select>.
    pub fn select_option(&mut self, selector: &str, value: &str) -> Result<()> {
        self.require(selector)?;
        let ok = self.eval(
            "([s, v]) => { const el = document.querySelector(s);
               if (![...el.options].some(o => o.value === v)) return false;
               el.value = v;
               el.dispatchEvent(new Event('input', {bubbles: true}));
               el.dispatchEvent(new Event('change', {bubbles: true})); return true; }",
            json!([selector, value]),
        )?;
        if ok != Value::Bool(true) {
            return Err(wb(format!("Option {value} not offered in {selector}")));
        }
        Ok(())
    }

    /// Like Playwright's `check`: tick a checkbox (by clicking it) unless it already is.
    pub fn check(&mut self, selector: &str) -> Result<()> {
        self.require(selector)?;
        self.eval("s => { const el = document.querySelector(s); if (!el.checked) el.click(); }", json!(selector))?;
        Ok(())
    }

    /// Click the first (or with `last`, the last) element matching `selector`.
    pub fn click(&mut self, selector: &str, last: bool) -> Result<()> {
        self.require(selector)?;
        self.eval(
            "([s, last]) => { const all = document.querySelectorAll(s);
               const el = last ? all[all.length - 1] : all[0];
               el.scrollIntoView({block: 'center'}); el.click(); }",
            json!([selector, last]),
        )?;
        Ok(())
    }

    /// Like Playwright's `set_input_files` on a file input (Chrome fires input/change itself).
    pub fn set_input_files(&mut self, selector: &str, files: &[String]) -> Result<()> {
        self.require(selector)?;
        let r = self.cdp.call(
            Some(&self.target.sid),
            "Runtime.evaluate",
            json!({"expression": format!("document.querySelector({})", json!(selector)), "returnByValue": false}),
            CALL_TIMEOUT,
        )?;
        let obj = r["result"]["objectId"].as_str().ok_or_else(|| wb(format!("File input not found: {selector}")))?.to_string();
        self.cdp.call(Some(&self.target.sid), "DOM.setFileInputFiles", json!({"files": files, "objectId": obj}), CALL_TIMEOUT)?;
        Ok(())
    }

    /// Best-effort network idle (500 ms with nothing in flight), giving up after `max`.
    pub fn wait_network_idle(&mut self, max: Duration) -> Result<bool> {
        self.cdp.wait_network_idle(&self.target.sid, Duration::from_millis(500), max)
    }

    pub fn sleep(&mut self, d: Duration) -> Result<()> {
        self.cdp.pump(d)
    }

    /// Run `(func)(arg)` (typically a click or requestSubmit), then wait for the page to navigate:
    /// a full page load or a Turbo (same-document) visit, followed by a best-effort network idle.
    /// Like Playwright's `with page.expect_navigation(wait_until="networkidle")`.
    pub fn act_and_wait_navigation(&mut self, func: &str, arg: Value, timeout: Duration) -> Result<Value> {
        let sid = self.target.sid.clone();
        self.cdp.drain(&sid);
        let out = self.eval(func, arg)?;
        let nav = self.cdp.wait_event(
            |e| {
                (is_event(e, &sid, "Page.frameNavigated") && e["params"]["frame"].get("parentId").is_none())
                    || is_event(e, &sid, "Page.navigatedWithinDocument")
            },
            timeout,
        )?;
        let Some(nav) = nav else {
            return Err(wb(format!(
                "Browser error (TimeoutError): the page did not navigate within {}s. \
                 Check Wrapbook before retrying, or the action may run twice.",
                timeout.as_secs()
            )));
        };
        if nav["method"] == "Page.frameNavigated" {
            self.cdp.wait_event(|e| is_event(e, &sid, "Page.loadEventFired"), timeout)?;
        }
        self.wait_network_idle(Duration::from_secs(15))?;
        Ok(out)
    }

    /// Run `(func)(arg)`, then wait for the HTTP response to a `method` request whose URL ends with
    /// `url_suffix` (query ignored), returning its status. A redirect counts as the response.
    /// `method` may list alternatives joined with `|` (e.g. `POST|PATCH`).
    /// Like Playwright's `with page.expect_response(...)`.
    pub fn act_and_wait_response(&mut self, func: &str, arg: Value, method: &str, url_suffix: &str, timeout: Duration) -> Result<u16> {
        let sid = self.target.sid.clone();
        self.cdp.drain(&sid);
        self.eval(func, arg)?;
        let deadline = Instant::now() + timeout;
        let mut request_id: Option<String> = None;
        while Instant::now() < deadline {
            let left = deadline.saturating_duration_since(Instant::now());
            let rid = request_id.clone();
            let ev = self.cdp.wait_event(
                |e| {
                    if e.get("sessionId").and_then(Value::as_str) != Some(sid.as_str()) {
                        return false;
                    }
                    match (e["method"].as_str(), &rid) {
                        (Some("Network.requestWillBeSent"), None) => {
                            let r = &e["params"]["request"];
                            let u = r["url"].as_str().unwrap_or("");
                            let u = u.split('?').next().unwrap_or(u);
                            r["method"].as_str().is_some_and(|m| method.split('|').any(|x| x == m)) && u.ends_with(url_suffix)
                        }
                        (Some("Network.requestWillBeSent"), Some(id)) => {
                            e["params"]["requestId"].as_str() == Some(id) && e["params"].get("redirectResponse").is_some()
                        }
                        (Some("Network.responseReceived"), Some(id)) => e["params"]["requestId"].as_str() == Some(id),
                        _ => false,
                    }
                },
                left,
            )?;
            let Some(ev) = ev else { break };
            match (ev["method"].as_str(), &request_id) {
                (Some("Network.requestWillBeSent"), None) => {
                    request_id = ev["params"]["requestId"].as_str().map(str::to_string);
                }
                (Some("Network.requestWillBeSent"), Some(_)) => {
                    return Ok(ev["params"]["redirectResponse"]["status"].as_u64().unwrap_or(0) as u16);
                }
                _ => return Ok(ev["params"]["response"]["status"].as_u64().unwrap_or(0) as u16),
            }
        }
        Err(wb(format!(
            "Browser error (TimeoutError): no response to {method} {url_suffix} within {}s. \
             Check Wrapbook before retrying, or it may be sent twice.",
            timeout.as_secs()
        )))
    }

    /// For a form save: [`act_and_wait_response`](Self::act_and_wait_response) on `action`, accepting
    /// whichever of POST/PATCH/PUT the browser sends (Rails' `_method=patch` goes out as POST), then
    /// network idle so Turbo has rendered the result. Returns the HTTP status (a redirect's own status
    /// counts); the caller decides what 4xx means. Never retries.
    pub fn act_and_wait_save(&mut self, func: &str, arg: Value, action: &str, timeout: Duration) -> Result<u16> {
        let status = self.act_and_wait_response(func, arg, "POST|PATCH|PUT", action, timeout)?;
        self.wait_network_idle(Duration::from_secs(15))?;
        self.sleep(Duration::from_millis(300))?;
        Ok(status)
    }

    /// FormData of the first form matching `form_selector`, without authenticity_token; files shown
    /// as `<file name sizeB>`. Returns `[[name, value], ...]`.
    pub fn form_data(&mut self, form_selector: &str) -> Result<Value> {
        self.eval(
            "sel => { const f = document.querySelector(sel); if (!f) return null;
               return [...new FormData(f).entries()].filter(([k]) => k !== 'authenticity_token')
                 .map(([k, v]) => [k, v instanceof File ? `<file ${v.name} ${v.size}B>` : v]); }",
            json!(form_selector),
        )
    }
}
