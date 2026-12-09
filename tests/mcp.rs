//! MCP server tests: the built binary speaks JSON-RPC over stdio. Offline by default; the live test is `#[ignore]`.
//!
//! No test here ever calls a write tool with `apply`/`confirm` against a browser: the write test runs with an
//! empty config dir and a dead CDP port, so the gate (or the missing browser) stops it.

use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use wrapbook_cli::cli;
use wrapbook_cli::mcp::tools::{self, Plan};

const BIN: &str = env!("CARGO_BIN_EXE_wrapbook-cli");

struct Client {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: u64,
}

impl Client {
    fn start(envs: &[(&str, &str)]) -> Client {
        let mut cmd = Command::new(BIN);
        cmd.arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        cmd.env_remove("WRAPBOOK_ALLOW_UNVERIFIED");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("spawn wrapbook-cli mcp");
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut c = Client { child, stdin, out, next: 1 };
        let init = c.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "wrapbook");
        c.notify("notifications/initialized");
        c
    }

    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str) {
        self.send(json!({"jsonrpc": "2.0", "method": method}));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(self.out.read_line(&mut line).unwrap() > 0, "server closed stdout");
            let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("non-JSON on stdout: {e}: {line}"));
            if v["id"] == json!(id) {
                return v;
            }
        }
    }

    /// Call a tool; returns (is_error, parsed JSON of the first text block).
    fn call(&mut self, name: &str, args: Value) -> (bool, Value) {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        let res = &r["result"];
        assert!(res.is_object(), "protocol error instead of tool result: {r}");
        let text = res["content"][0]["text"].as_str().unwrap_or_else(|| panic!("no text content: {r}"));
        let parsed = serde_json::from_str(text).unwrap_or_else(|_| json!({"raw": text}));
        (res["isError"] == true, parsed)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const READ_TOOLS: [&str; 20] = [
    "session_status", "list_projects", "project_timecards", "all_timecards", "open_weeks", "timecard",
    "timecard_allowances", "allowance_types", "payments", "paystub", "earnings_summary", "tax_documents",
    "onboarding_status", "project_documents", "sick_leave", "timecard_notes", "timecard_rates", "project_contacts",
    "invoices", "account_overview",
];
const WRITE_TOOLS: [&str; 6] =
    ["fill_timecard", "add_kit_fee", "add_allowance", "add_timecard_note", "request_sick_leave", "submit_timecard"];

#[test]
fn tools_list_has_28_valid_tools() {
    let mut c = Client::start(&[("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")]);
    let r = c.request("tools/list", json!({}));
    let tools = r["result"]["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 28);
    let names: HashSet<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names.len(), 28, "duplicate tool names");
    for n in READ_TOOLS.iter().chain(WRITE_TOOLS.iter()).chain(["login", "login_status"].iter()) {
        assert!(names.contains(n), "missing tool {n}");
    }
    for t in tools {
        let name = t["name"].as_str().unwrap();
        assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()), "{name}: no description");
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        let props = schema["properties"].as_object().unwrap_or_else(|| panic!("{name}: properties"));
        for req in schema.get("required").and_then(Value::as_array).into_iter().flatten() {
            assert!(props.contains_key(req.as_str().unwrap()), "{name}: required {req} not in properties");
        }
        for (pn, p) in props {
            assert!(p.get("type").is_some(), "{name}.{pn}: no type");
        }
        let read_only = t["annotations"]["readOnlyHint"] == true;
        let expect_read = READ_TOOLS.contains(&name) || name == "login_status";
        assert_eq!(read_only, expect_read, "{name}: readOnlyHint");
    }
}

#[test]
fn read_tool_without_browser_returns_error_result() {
    let mut c = Client::start(&[("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")]);
    let (is_err, v) = c.call("list_projects", json!({}));
    assert!(is_err);
    assert_eq!(v["error"], "BrowserNotRunning");
    let msg = v["message"].as_str().unwrap();
    assert!(msg.contains("`login`") && msg.contains("wrapbook-cli auth login"), "missing login hint: {msg}");
    // The server survives and still answers.
    let (_, again) = c.call("session_status", json!({}));
    assert_eq!(again["error"], "BrowserNotRunning");
}

#[test]
fn login_status_without_browser_reports_not_running() {
    let mut c = Client::start(&[("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")]);
    let (is_err, v) = c.call("login_status", json!({}));
    assert!(!is_err);
    assert_eq!(v["browser_running"], false);
    assert_eq!(v["logged_in"], false);
}

#[test]
fn applied_write_is_refused_by_the_gate() {
    let home = tempfile::tempdir().unwrap();
    // WRAPBOOK_ALLOW_UNVERIFIED must not unlock anything over MCP; set it to prove that.
    let mut c = Client::start(&[
        ("WRAPBOOK_CLI_HOME", home.path().to_str().unwrap()),
        ("WRAPBOOK_CDP_URL", "http://127.0.0.1:9"),
        ("WRAPBOOK_ALLOW_UNVERIFIED", "1"),
    ]);
    let (is_err, v) = c.call(
        "add_kit_fee",
        json!({"project_id": 1, "timecard_id": 2, "date": "2026-01-05", "daily_amount": 50, "units": 2, "kit_items": "x", "apply": true}),
    );
    assert!(is_err);
    assert_eq!(v["error"], "UsageError");
    assert!(v["message"].as_str().unwrap().contains("has not been verified"), "{v}");

    let (is_err, v) = c.call("submit_timecard", json!({"project_id": 1, "timecard_id": 2, "confirm": true}));
    assert!(is_err);
    assert_eq!(v["error"], "UsageError", "{v}");
    // Nothing was written to the config dir.
    assert!(std::fs::read_dir(home.path()).unwrap().next().is_none(), "write attempt left files behind");
}

#[test]
fn validation_errors_are_tool_results() {
    let mut c = Client::start(&[("WRAPBOOK_CDP_URL", "http://127.0.0.1:9")]);
    let (is_err, v) = c.call("timecard", json!({"project_id": 0, "timecard_id": 5}));
    assert!(is_err);
    assert_eq!(v["error"], "ValueError");
    assert!(v["message"].as_str().unwrap().contains("project_id must be a positive integer"));
    let (_, v) = c.call("earnings_summary", json!({"year": 1999}));
    assert_eq!(v["message"], "year out of range");
    let (_, v) = c.call("fill_timecard", json!({"project_id": 1, "timecard_id": 2, "days": [{"date": "5 Jan"}]}));
    assert_eq!(v["message"], "dates must be YYYY-MM-DD");
    let (_, v) = c.call("fill_timecard", json!({"project_id": 1, "timecard_id": 2, "days": []}));
    assert_eq!(v["message"], "days must contain 1 to 7 entries");
    let (_, v) = c.call("add_timecard_note", json!({"project_id": 1, "timecard_id": 2, "text": "x".repeat(2001)}));
    assert!(v["message"].as_str().unwrap().contains("too long"));
}

#[test]
fn unknown_tool_is_a_protocol_error() {
    let mut c = Client::start(&[]);
    let r = c.request("tools/call", json!({"name": "nope", "arguments": {}}));
    assert!(r["error"].is_object(), "{r}");
}

/// Every plan the catalogue can build must be a command line the real clap tree accepts.
#[test]
fn plans_parse_with_the_cli_grammar() {
    let samples: Vec<(&str, Value)> = vec![
        ("session_status", json!({})),
        ("list_projects", json!({"include_past": true})),
        ("project_timecards", json!({"project_id": 7})),
        ("all_timecards", json!({})),
        ("open_weeks", json!({"project_id": 7})),
        ("timecard", json!({"project_id": 7, "timecard_id": 9})),
        ("timecard_allowances", json!({"project_id": 7, "timecard_id": 9})),
        ("allowance_types", json!({"project_id": 7, "timecard_id": 9})),
        ("payments", json!({"max_pages": 99})),
        ("paystub", json!({"payment_id": 3})),
        ("earnings_summary", json!({"year": 2026})),
        ("tax_documents", json!({})),
        ("onboarding_status", json!({"project_id": 7})),
        ("project_documents", json!({"project_id": 7})),
        ("sick_leave", json!({})),
        ("timecard_notes", json!({"project_id": 7, "timecard_id": 9})),
        ("timecard_rates", json!({"project_id": 7, "timecard_id": 9})),
        ("project_contacts", json!({"project_id": 7})),
        ("invoices", json!({"project_id": 7})),
        ("account_overview", json!({})),
        (
            "fill_timecard",
            json!({"project_id": 7, "timecard_id": 9, "apply": true, "days": [
                {"date": "2026-01-05", "start": "7am", "end": "7:30pm", "meals": ["1pm-1:30pm", "6pm-6:30pm", "9pm-9:30pm"], "rate": "prep"},
                {"date": "2026-01-06", "clear": true}]}),
        ),
        ("add_kit_fee", json!({"project_id": 7, "timecard_id": 9, "date": "2026-01-05", "daily_amount": 50, "units": 2.5, "kit_items": "Camera", "apply": true})),
        ("add_allowance", json!({"project_id": 7, "timecard_id": 9, "kind": "mileage", "date": "2026-01-05", "miles": 12.5, "notes": "n", "apply": true})),
        ("add_allowance", json!({"project_id": 7, "timecard_id": 9, "kind": "per-diem", "date": "2026-01-05", "amount": 35, "units": 3})),
        ("add_timecard_note", json!({"project_id": 7, "timecard_id": 9, "text": "hello", "apply": true})),
        ("request_sick_leave", json!({"project_id": 7, "date": "2026-01-05", "hours": 8, "notes": "n", "apply": true})),
        ("submit_timecard", json!({"project_id": 7, "timecard_id": 9, "confirm": true})),
    ];
    let catalogue = tools::all();
    let covered: HashSet<&str> = samples.iter().map(|(n, _)| *n).collect();
    for t in &catalogue {
        if t.kind != tools::Kind::Login {
            assert!(covered.contains(t.name), "no plan sample for {}", t.name);
        }
    }
    for (name, args) in samples {
        let def = catalogue.iter().find(|t| t.name == name).unwrap();
        let plan = (def.plan)(args.as_object().unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let Plan::Steps { steps, mode, .. } = plan else { panic!("{name}: expected steps") };
        assert_eq!(mode == wrapbook_cli::mcp::runner::Mode::Write, def.kind == tools::Kind::Write, "{name}: mode");
        for step in steps {
            let argv = std::iter::once("wrapbook-cli".to_string()).chain(step.iter().cloned());
            if let Err(e) = cli::build().try_get_matches_from(argv) {
                panic!("{name}: {step:?} rejected by the CLI grammar: {e}");
            }
        }
    }
}

#[test]
fn http_addr_and_path_helpers() {
    use wrapbook_cli::mcp::{normalize_path, parse_addr};
    assert_eq!(parse_addr("8947").unwrap().to_string(), "127.0.0.1:8947");
    assert_eq!(parse_addr(":8947").unwrap().to_string(), "127.0.0.1:8947");
    assert_eq!(parse_addr("172.17.0.1:8947").unwrap().to_string(), "172.17.0.1:8947");
    assert!(parse_addr("nonsense").is_err());
    assert_eq!(normalize_path("secret/mcp/"), "/secret/mcp");
    assert_eq!(normalize_path("/"), "/");
}

/// Live: needs the dedicated Chrome logged in on CDP 127.0.0.1:9741. Read-only tools only.
#[test]
#[ignore = "needs a logged-in Wrapbook Chrome on 127.0.0.1:9741"]
fn live_list_projects_and_login_status() {
    let mut c = Client::start(&[("WRAPBOOK_CDP_URL", "http://127.0.0.1:9741")]);
    let (is_err, st) = c.call("login_status", json!({}));
    assert!(!is_err, "{st}");
    assert_eq!(st["browser_running"], true);
    assert_eq!(st["logged_in"], true, "log in to the Wrapbook Chrome first");
    let (is_err, projects) = c.call("list_projects", json!({}));
    assert!(!is_err, "list_projects failed: {}", projects["error"]);
    assert!(projects.is_object() || projects.is_array());
    // Second call reuses the warm connection.
    let (is_err, _) = c.call("list_projects", json!({"include_past": true}));
    assert!(!is_err);
}
