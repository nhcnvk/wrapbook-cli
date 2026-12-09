//! A small synchronous Chrome DevTools Protocol client.
//!
//! One websocket to the browser endpoint; tabs are attached with `flatten: true`, so every
//! command and event carries a `sessionId`. Events that arrive while waiting for a command's
//! reply are buffered, and network activity is tracked per session so callers can wait for
//! "network idle" the way Playwright does.

use crate::error::{Result, WbError};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

const MAX_BUFFERED_EVENTS: usize = 4000;
const POLL: Duration = Duration::from_millis(100);

fn browser_err(what: &str, detail: impl std::fmt::Display) -> WbError {
    WbError::new(
        "WrapbookError",
        format!("Browser error ({what}): {detail}. Check `browser status`, then retry."),
    )
}

/// GET `<base>/json/version` with a plain HTTP/1.0 request (no HTTP client needed for localhost).
pub fn http_get_json(base: &str, path: &str, timeout: Duration) -> Option<Value> {
    let u = url::Url::parse(base).ok()?;
    let host = u.host_str()?.to_string();
    let port = u.port_or_known_default()?;
    let addr = format!("{host}:{port}");
    let sock = std::net::ToSocketAddrs::to_socket_addrs(&addr).ok()?.next()?;
    let mut s = TcpStream::connect_timeout(&sock, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n").ok()?;
    // Chrome may keep the connection open, so read until Content-Length is satisfied.
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let len = head
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string()))
                .and_then(|v| v.parse::<usize>().ok());
            if len.is_some_and(|l| body.len() >= l) {
                break;
            }
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let body = text.split_once("\r\n\r\n")?.1;
    serde_json::from_str(body).ok()
}

pub struct Cdp {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: VecDeque<Value>,
    inflight: HashMap<String, HashSet<String>>,
    last_net: HashMap<String, Instant>,
}

impl Cdp {
    pub fn connect(ws_url: &str) -> Result<Cdp> {
        let cfg = WebSocketConfig::default()
            .max_message_size(Some(512 << 20))
            .max_frame_size(Some(512 << 20));
        let (mut ws, _) = tungstenite::client::connect_with_config(ws_url, Some(cfg), 3)
            .map_err(|e| browser_err("connect", e))?;
        if let MaybeTlsStream::Plain(s) = ws.get_mut() {
            let _ = s.set_read_timeout(Some(POLL));
            let _ = s.set_nodelay(true);
        }
        Ok(Cdp { ws, next_id: 0, events: VecDeque::new(), inflight: HashMap::new(), last_net: HashMap::new() })
    }

    /// Read one message (or nothing within the poll interval). Events are tracked and buffered.
    fn read_one(&mut self) -> Result<Option<Value>> {
        match self.ws.read() {
            Ok(Message::Text(t)) => {
                let v: Value = serde_json::from_str(t.as_str()).map_err(|e| browser_err("bad CDP message", e))?;
                if v.get("method").is_some() {
                    self.track(&v);
                }
                Ok(Some(v))
            }
            Ok(Message::Close(_)) => Err(browser_err("connection closed", "Chrome closed the DevTools connection")),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(browser_err("websocket", e)),
        }
    }

    fn track(&mut self, ev: &Value) {
        let Some(sid) = ev.get("sessionId").and_then(Value::as_str) else { return };
        let method = ev["method"].as_str().unwrap_or("");
        let rid = ev["params"]["requestId"].as_str().unwrap_or("").to_string();
        match method {
            "Network.requestWillBeSent" => {
                self.inflight.entry(sid.to_string()).or_default().insert(rid);
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                if let Some(s) = self.inflight.get_mut(sid) {
                    s.remove(&rid);
                }
            }
            _ => return,
        }
        self.last_net.insert(sid.to_string(), Instant::now());
    }

    fn buffer(&mut self, ev: Value) {
        if self.events.len() >= MAX_BUFFERED_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(ev);
    }

    /// Send a command and wait for its reply. `session` is a flattened target session id.
    pub fn call(&mut self, session: Option<&str>, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        self.ws
            .send(Message::text(msg.to_string()))
            .map_err(|e| browser_err("send", e))?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let Some(v) = self.read_one()? else { continue };
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(e) = v.get("error") {
                    let m = e["message"].as_str().unwrap_or("CDP error");
                    return Err(browser_err(method, m));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
            if v.get("method").is_some() {
                self.buffer(v);
            }
        }
        Err(browser_err("TimeoutError", format!("{method} did not answer within {}s", timeout.as_secs())))
    }

    /// Wait for the first event (buffered or new) matching `pred`, removing it from the buffer.
    pub fn wait_event(&mut self, pred: impl Fn(&Value) -> bool, timeout: Duration) -> Result<Option<Value>> {
        if let Some(pos) = self.events.iter().position(&pred) {
            return Ok(self.events.remove(pos));
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let Some(v) = self.read_one()? else { continue };
            if v.get("method").is_none() {
                continue;
            }
            if pred(&v) {
                return Ok(Some(v));
            }
            self.buffer(v);
        }
        Ok(None)
    }

    /// Drop buffered events of one session (before an action whose events we then wait for).
    pub fn drain(&mut self, session: &str) {
        self.events.retain(|e| e.get("sessionId").and_then(Value::as_str) != Some(session));
    }

    /// Keep reading for `d`, buffering events (lets network tracking catch up).
    pub fn pump(&mut self, d: Duration) -> Result<()> {
        let deadline = Instant::now() + d;
        while Instant::now() < deadline {
            if let Some(v) = self.read_one()? {
                if v.get("method").is_some() {
                    self.buffer(v);
                }
            }
        }
        Ok(())
    }

    /// Best-effort network idle: no request in flight for `quiet`, giving up after `max`.
    /// Returns whether idle was reached.
    pub fn wait_network_idle(&mut self, session: &str, quiet: Duration, max: Duration) -> Result<bool> {
        let start = Instant::now();
        loop {
            let busy = self.inflight.get(session).map(|s| !s.is_empty()).unwrap_or(false);
            let last = self.last_net.get(session).copied().unwrap_or(start);
            let since = Instant::now().duration_since(last.max(start));
            if !busy && since >= quiet {
                return Ok(true);
            }
            if start.elapsed() >= max {
                return Ok(false);
            }
            if let Some(v) = self.read_one()? {
                if v.get("method").is_some() {
                    self.buffer(v);
                }
            }
        }
    }

    pub fn forget_session(&mut self, session: &str) {
        self.drain(session);
        self.inflight.remove(session);
        self.last_net.remove(session);
    }
}

pub fn is_event(ev: &Value, session: &str, method: &str) -> bool {
    ev.get("sessionId").and_then(Value::as_str) == Some(session) && ev["method"].as_str() == Some(method)
}
