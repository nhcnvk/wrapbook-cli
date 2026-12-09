//! `wrapbook-cli mcp`: an MCP server over the same code the CLI runs.
//!
//! Transports: stdio (default; `claude mcp add wrapbook -- wrapbook-cli mcp`, Claude Desktop) and streamable
//! HTTP (`--http ADDR [--path /secret/mcp]`) for a hosted gateway. Tools are listed in [`tools`]; commands
//! run in-process through [`runner::Runner`], which keeps one warm Chrome connection. See docs/ARCHITECTURE.md.

pub mod runner;
pub mod tools;

use crate::cli::VERSION;
use crate::ctx::pretty;
use crate::error::{Result, WbError};
use clap::{Arg, ArgAction, ArgMatches, Command};
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler, ServiceExt};
use runner::Runner;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tools::{Args, Kind, MAX_OUT, Plan, ToolDef};

pub fn command() -> Command {
    Command::new("mcp")
        .about("Run as an MCP server (stdio by default, or streamable HTTP with --http).")
        .long_about(
            "Run as an MCP server exposing the Wrapbook tools to Claude and other MCP clients.\n\n\
             Default: stdio (`claude mcp add wrapbook -- wrapbook-cli mcp`). With --http ADDR it serves \
             streamable HTTP instead, bound only to ADDR (default host 127.0.0.1). Writes are dry runs unless the \
             tool is called with apply/confirm=true, and the CLI's own write gates still apply.",
        )
        .arg(Arg::new("stdio").long("stdio").action(ArgAction::SetTrue).conflicts_with("http").help("Speak MCP on stdin/stdout (default)"))
        .arg(Arg::new("http").long("http").value_name("ADDR").help("Serve streamable HTTP on ADDR, e.g. 127.0.0.1:8947 (or just a port)"))
        .arg(Arg::new("path").long("path").value_name("PATH").default_value("/mcp").env("WRAPBOOK_MCP_PATH").hide_env_values(true).requires("http")
            .help("URL path to serve under, e.g. /secret/mcp (treat it as a secret; prefer WRAPBOOK_MCP_PATH so it isn't visible in `ps`)"))
        .arg(Arg::new("allowed_host").long("allowed-host").value_name("HOST[:PORT]").action(ArgAction::Append).requires("http")
            .help("Extra Host header value to accept (default: localhost, 127.0.0.1, ::1 and the bind address)"))
}

/// Entry point from the CLI. Never returns an error to `main`: prints it and gives the exit code.
pub fn run_cli(m: &ArgMatches) -> i32 {
    match run(m) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {}", e.message);
            e.exit_code()
        }
    }
}

fn run(m: &ArgMatches) -> Result<()> {
    let http = m.get_one::<String>("http").map(|a| parse_addr(a)).transpose()?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| WbError::new("RuntimeError", e.to_string()))?;
    let server = WrapbookServer::new();
    match http {
        None => {
            let (read, write) = stdio_streams()?;
            rt.block_on(serve_stdio(server, read, write))
        }
        Some(addr) => {
            let path = normalize_path(m.get_one::<String>("path").map(String::as_str).unwrap_or("/mcp"));
            let mut hosts: Vec<String> = m.get_many::<String>("allowed_host").map(|v| v.cloned().collect()).unwrap_or_default();
            hosts.extend(["localhost", "127.0.0.1", "::1"].map(String::from));
            hosts.push(addr.to_string());
            if !addr.ip().is_loopback() && !addr.ip().is_unspecified() {
                hosts.push(addr.ip().to_string());
            }
            rt.block_on(serve_http(server, addr, &path, hosts))
        }
    }
}

/// `host:port`, or a bare port (`8947`, `:8947`) which means 127.0.0.1.
pub fn parse_addr(s: &str) -> Result<SocketAddr> {
    let t = s.trim();
    let t = t.strip_prefix(':').unwrap_or(t);
    if let Ok(port) = t.parse::<u16>() {
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    t.parse().map_err(|_| WbError::usage(format!("--http expects ADDR like 127.0.0.1:8947, got `{s}`")))
}

pub fn normalize_path(p: &str) -> String {
    let t = p.trim().trim_end_matches('/');
    if t.is_empty() { "/".into() } else if t.starts_with('/') { t.to_string() } else { format!("/{t}") }
}

// ── handler ──────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct WrapbookServer {
    runner: Arc<Runner>,
    tools: Arc<Vec<ToolDef>>,
}

impl WrapbookServer {
    pub fn new() -> Self {
        WrapbookServer { runner: Arc::new(Runner::new()), tools: Arc::new(tools::all()) }
    }

    fn tool_list(&self) -> Vec<Tool> {
        self.tools
            .iter()
            .map(|t| {
                let schema = match (t.schema)() {
                    Value::Object(m) => m,
                    _ => unreachable!("tool schemas are objects"),
                };
                let ann = match t.kind {
                    Kind::Read => ToolAnnotations::new().read_only(true).open_world(true),
                    Kind::Write | Kind::Login => ToolAnnotations::new().read_only(false).destructive(false).open_world(true),
                };
                let ann = if t.name == "login_status" { ToolAnnotations::new().read_only(true).open_world(true) } else { ann };
                Tool::new(t.name, t.description, Arc::new(schema)).with_annotations(ann)
            })
            .collect()
    }

    /// Run one tool call to its final text. Always a tool-level result, never a protocol error.
    async fn call(&self, name: &str, args: Args) -> Option<CallToolResult> {
        let def = self.tools.iter().find(|t| t.name == name)?;
        let plan = match (def.plan)(&args) {
            Ok(p) => p,
            Err(e) => return Some(error_result(&e)),
        };
        let timeout_s = match &plan {
            Plan::Steps { timeout_s, .. } => *timeout_s,
            Plan::Login | Plan::LoginStatus => 90,
        };
        let runner = self.runner.clone();
        let job = tokio::task::spawn_blocking(move || execute(&runner, plan));
        let out = match tokio::time::timeout(Duration::from_secs(timeout_s), job).await {
            Ok(Ok(res)) => res,
            Ok(Err(join)) => Err(WbError::new("InternalError", format!("tool task failed: {join}"))),
            Err(_) => Err(WbError::new("Timeout", format!("wrapbook-cli took longer than {timeout_s}s"))),
        };
        Some(match out {
            Ok(v) => CallToolResult::success(vec![ContentBlock::text(truncate(pretty(&v)))]),
            Err(e) => error_result(&e),
        })
    }
}

impl Default for WrapbookServer {
    fn default() -> Self {
        Self::new()
    }
}

fn execute(runner: &Runner, plan: Plan) -> Result<Value> {
    match plan {
        Plan::Steps { mode, steps, .. } => runner.run_steps(mode, &steps),
        Plan::LoginStatus => runner.with_browser(crate::login::status),
        Plan::Login => runner.with_browser(crate::login::start),
    }
}

/// `{"error", "message"}`, with the login hint when the failure is about the browser or the login.
pub fn error_value(e: &WbError) -> Value {
    let mut message = e.message.clone();
    let needs_login = matches!(e.kind, "AuthError" | "BrowserNotRunning")
        || message.contains("not logged in")
        || message.contains("not running on");
    if needs_login {
        message.push_str(tools::LOGIN_HINT);
    }
    json!({"error": e.kind, "message": message})
}

fn error_result(e: &WbError) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(truncate(pretty(&error_value(e))))])
}

fn truncate(s: String) -> String {
    if s.len() <= MAX_OUT {
        return s;
    }
    let mut end = MAX_OUT;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[truncated]", &s[..end])
}

impl ServerHandler for WrapbookServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("wrapbook", VERSION))
            .with_instructions(tools::INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.tool_list()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tool_list().into_iter().find(|t| t.name == name)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, McpError> {
        let args = request.arguments.unwrap_or_default();
        match self.call(&request.name, args).await {
            Some(r) => Ok(r.into()),
            None => Err(McpError::invalid_params(format!("Unknown tool: {}", request.name), None)),
        }
    }
}

// ── transports ───────────────────────────────────────────────────────────

type Reader = Box<dyn tokio::io::AsyncRead + Send + Unpin>;
type Writer = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;

/// stdin plus a private copy of stdout. On Unix, fd 1 is then pointed at stderr, so a stray `println!`
/// anywhere in the CLI code can never corrupt the protocol stream.
fn stdio_streams() -> Result<(Reader, Writer)> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: plain fd duplication; the new fd is owned by the File below.
        let out = unsafe { libc::dup(1) };
        if out < 0 {
            return Err(WbError::new("OSError", "could not duplicate stdout"));
        }
        unsafe { libc::dup2(2, 1) };
        let file = unsafe { std::fs::File::from_raw_fd(out) };
        Ok((Box::new(tokio::io::stdin()), Box::new(tokio::fs::File::from_std(file))))
    }
    #[cfg(not(unix))]
    {
        Ok((Box::new(tokio::io::stdin()), Box::new(tokio::io::stdout())))
    }
}

async fn serve_stdio(server: WrapbookServer, read: Reader, write: Writer) -> Result<()> {
    let running = server
        .serve((read, write))
        .await
        .map_err(|e| WbError::new("McpError", format!("MCP initialization failed: {e}")))?;
    let _ = running.waiting().await;
    // A blocked stdin read can't be cancelled; leave without waiting for the runtime to drain.
    std::process::exit(0);
}

async fn serve_http(server: WrapbookServer, addr: SocketAddr, path: &str, hosts: Vec<String>) -> Result<()> {
    use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
    use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
    let ct = tokio_util::sync::CancellationToken::new();
    let config = StreamableHttpServerConfig::default().with_allowed_hosts(hosts);
    let mut config = config;
    config.cancellation_token = ct.child_token();
    let service = StreamableHttpService::new(move || Ok(server.clone()), Arc::new(LocalSessionManager::default()), config);
    let router = if path == "/" {
        axum::Router::new().fallback_service(service)
    } else {
        axum::Router::new().nest_service(path, service)
    };
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| WbError::new("OSError", format!("could not bind {addr}: {e}")))?;
    // The path is the access secret for a hosted gateway: never log it.
    eprintln!("wrapbook-cli mcp: streamable HTTP on {addr}{}", if path == "/mcp" { "/mcp" } else { " (custom path)" });
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            ct.cancel();
        })
        .await
        .map_err(|e| WbError::new("OSError", e.to_string()))
}
