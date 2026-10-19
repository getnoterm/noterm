//! NoTerm MCP thin client (stdio transport).
//!
//! Architecture iron rule (AGENTS.md): this binary holds no local state
//! of its own — every operation goes through the local HTTP API to the
//! Engine instance inside the GUI process, one single state authority.
//! When the GUI is not running, all tools return a friendly error guiding
//! the user to open NoTerm first.
//!
//! Tool-surface convention: deleting a project is deliberately not
//! exposed to Agents — irreversible operations are left for the user to
//! confirm in the GUI; if it must ever be opened up, design a
//! confirmation mechanism first rather than patching it in later as an
//! oversight.
//!
//! Config discovery: prefer the `NOTERM_API_TOKEN` / `NOTERM_API_PORT`
//! env vars; otherwise read the token file the GUI persists by default
//! (the macOS app data dir) and use the default port.

use std::sync::Arc;
use std::time::Duration;

use rmcp::{
    ServerHandler, ServiceExt, handler::server::wrapper::Parameters, schemars, tool, tool_handler,
    tool_router, transport::stdio,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// Kept in sync with noterm-server::DEFAULT_PORT (deliberately not
/// depending on that crate to stay thin)
const DEFAULT_PORT: u16 = 19858;

/// Unified hint when the GUI is not running / the API is unreachable
const NO_TERM_HINT: &str = "Cannot reach the NoTerm local service: open the NoTerm app first";

/// Request timeout hint: the connection works (the app is running) but
/// the operation exceeded the 15s client cap (stop's 4s grace + 5s
/// terminal-state wait, restart adds a spawn — slow machines can come
/// close). Kept separate from connection failure so an Agent is not
/// misled into debugging an app that is clearly open
const TIMEOUT_HINT: &str = "NoTerm is connected but the request timed out: the operation may still be in progress — retry shortly or check state with noterm_list";

#[derive(Debug, Clone)]
struct ApiClient {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl ApiClient {
    fn from_env() -> Self {
        let port = std::env::var("NOTERM_API_PORT")
            .ok()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(DEFAULT_PORT);
        let token = std::env::var("NOTERM_API_TOKEN").ok().unwrap_or_else(|| {
            // Prefer the new id's data dir; the legacy id (run.noterm.app)
            // dir only serves as a transitional fallback before the new
            // app has restarted once (the app migrates on startup; see
            // src-tauri lib.rs)
            let candidates = ["run.noterm.desktop", "run.noterm.app"];
            candidates
                .iter()
                .find_map(|dir| {
                    std::env::var("HOME")
                        .ok()
                        .map(|home| {
                            std::path::Path::new(&home)
                                .join("Library/Application Support")
                                .join(dir)
                                .join("agent-token")
                        })
                        .and_then(|path| std::fs::read_to_string(path).ok())
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty())
                })
                .unwrap_or_default()
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            token,
            // The engine API is always on 127.0.0.1: environment proxies
            // are disabled — http_proxy would hijack loopback requests
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .no_proxy()
                .build()
                .expect("reqwest client"),
        }
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        query: Option<&[(&str, String)]>,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("x-noterm-token", &self.token)
            // Attribution marker: the activity timeline uses it to tell
            // MCP operations from bare API calls
            .header("x-noterm-client", "mcp");
        if let Some(q) = query {
            request = request.query(q);
        }
        if let Some(b) = body {
            request = request.json(&b);
        }
        let response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                TIMEOUT_HINT.to_string()
            } else {
                NO_TERM_HINT.to_string()
            }
        })?;
        let value: Value = response
            .json()
            .await
            .map_err(|e| format!("failed to parse response: {e}"))?;
        if value["ok"] == json!(true) {
            Ok(value["data"].clone())
        } else {
            Err(value["error"]["message"]
                .as_str()
                .unwrap_or("unknown error")
                .to_string())
        }
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        self.send(reqwest::Method::GET, path, None, None).await
    }

    async fn post(&self, path: &str) -> Result<Value, String> {
        self.send(reqwest::Method::POST, path, None, None).await
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<Value, String> {
        self.send(reqwest::Method::POST, path, None, Some(body))
            .await
    }

    async fn put_json(&self, path: &str, body: Value) -> Result<Value, String> {
        self.send(reqwest::Method::PUT, path, None, Some(body))
            .await
    }
}

/// Unified rendering: success prints data as pretty JSON; failure prints
/// an ok:false structure (business failures are not raised as MCP tool
/// errors — easier for the Agent side to read)
fn render(result: Result<Value, String>) -> String {
    match result {
        Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string()),
        Err(e) => json!({ "ok": false, "error": { "message": e } }).to_string(),
    }
}

#[derive(Clone)]
struct NoTermMcp {
    api: Arc<ApiClient>,
}

impl NoTermMcp {
    fn new() -> Self {
        Self {
            api: Arc::new(ApiClient::from_env()),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct IdParams {
    /// Project id (query noterm_list first to obtain it)
    id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LogsParams {
    /// Project id
    id: String,
    /// How many recent lines to return (default 200, max 2000)
    n: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CreateParams {
    /// Project name (e.g. "docs frontend"; must not be empty)
    name: String,
    /// Project working directory (absolute path)
    path: String,
    /// Start command (run in shell mode, e.g. `npm run dev`)
    command: String,
    /// Environment variables (optional)
    env: Option<std::collections::BTreeMap<String, String>>,
    /// Access URL (optional; the engine auto-detects it from startup logs
    /// when omitted)
    url: Option<String>,
    /// Note (optional; shown on card and list secondary lines)
    note: Option<String>,
    /// Group tags (optional; used for sidebar filtering)
    tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct UpdateParams {
    /// Project id (query noterm_list first to obtain it)
    id: String,
    /// New project name (omit to keep unchanged)
    name: Option<String>,
    /// New working directory (omit to keep unchanged)
    path: Option<String>,
    /// New start command (omit to keep unchanged)
    command: Option<String>,
    /// Environment variables replaced as a whole (omit to keep unchanged)
    env: Option<std::collections::BTreeMap<String, String>>,
    /// Access URL; pass an empty string to clear it (omit to keep
    /// unchanged)
    url: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CliReportParams {
    /// Installed CLI executable name (e.g. gh / claude; must not be empty)
    name: String,
    /// Package-manager package name (optional; especially useful when a
    /// scoped package differs from the bin name, e.g.
    /// @anthropic-ai/claude-code)
    package: Option<String>,
    /// Installed version (optional)
    version: Option<String>,
    /// Source hint (optional: "npm" / "homebrew" / "cargo" / "pipx" /
    /// "go" / "standalone")
    source: Option<String>,
    /// Name of the Agent that performed the install (optional, defaults
    /// to "MCP")
    agent: Option<String>,
}

#[tool_router]
impl NoTermMcp {
    #[tool(description = "List all local service projects managed by NoTerm with live status")]
    async fn noterm_list(&self) -> String {
        render(self.api.get("/api/projects").await)
    }

    #[tool(
        description = "Create (register) a new local service project; returns the new project id"
    )]
    async fn noterm_create(&self, Parameters(p): Parameters<CreateParams>) -> String {
        if p.name.trim().is_empty() {
            return render(Err("project name must not be empty".into()));
        }
        let mut config = json!({
            "id": "",
            "name": p.name,
            "path": p.path,
            "command": p.command,
            "env": p.env.unwrap_or_default(),
        });
        if let Some(url) = p.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            config["url"] = json!(url);
            // A manually entered URL is never overwritten by
            // auto-detection ("once set, remembered")
            config["url_auto"] = json!(false);
        }
        if let Some(note) = p.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            config["note"] = json!(note);
        }
        if let Some(tags) = p.tags {
            let cleaned: Vec<String> = tags
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if !cleaned.is_empty() {
                config["tags"] = json!(cleaned);
            }
        }
        render(self.api.post_json("/api/projects", config).await)
    }

    #[tool(
        description = "Update a project config: pass only the fields to change, others keep their current values; a running service picks them up on next start"
    )]
    async fn noterm_update(&self, Parameters(p): Parameters<UpdateParams>) -> String {
        if p.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
            return render(Err("project name must not be empty".into()));
        }
        // Merge onto the current config so passing a single field doesn't
        // blank the others
        let mut config = match self.api.get(&format!("/api/projects/{}", p.id)).await {
            Ok(snapshot) => snapshot["config"].clone(),
            Err(e) => return render(Err(e)),
        };
        if let Some(name) = p.name {
            config["name"] = json!(name);
        }
        if let Some(path) = p.path {
            config["path"] = json!(path);
        }
        if let Some(command) = p.command {
            config["command"] = json!(command);
        }
        if let Some(env) = p.env {
            config["env"] = json!(env);
        }
        if let Some(url) = p.url {
            let trimmed = url.trim();
            // A manually edited URL switches to manual management and is
            // no longer overwritten by auto-detection; empty string =
            // clear
            config["url_auto"] = json!(false);
            if trimmed.is_empty() {
                if let Some(obj) = config.as_object_mut() {
                    obj.remove("url");
                }
            } else {
                config["url"] = json!(trimmed);
            }
        }
        render(
            self.api
                .put_json(&format!("/api/projects/{}", p.id), config)
                .await,
        )
    }

    #[tool(description = "Start the specified local service project")]
    async fn noterm_start(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.post(&format!("/api/projects/{id}/start")).await)
    }

    #[tool(
        description = "Stop the specified local service project (graceful quit first, force-kill on timeout)"
    )]
    async fn noterm_stop(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.post(&format!("/api/projects/{id}/stop")).await)
    }

    #[tool(
        description = "Restart the specified local service project (equivalent to start when not running)"
    )]
    async fn noterm_restart(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.post(&format!("/api/projects/{id}/restart")).await)
    }

    #[tool(
        description = "Get one project's details: status / pid / port / path / start command / access URL"
    )]
    async fn noterm_status(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.get(&format!("/api/projects/{id}")).await)
    }

    #[tool(description = "Fetch the project's recent log output")]
    async fn noterm_logs(
        &self,
        Parameters(LogsParams { id, n }): Parameters<LogsParams>,
    ) -> String {
        render(
            self.api
                .send(
                    reqwest::Method::GET,
                    &format!("/api/projects/{id}/logs"),
                    Some(&[("n", (n.unwrap_or(200).min(2000)).to_string())]),
                    None,
                )
                .await,
        )
    }

    #[tool(
        description = "Get the project's access URL (returns manual-setup guidance when unconfigured)"
    )]
    async fn noterm_url(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        match self.api.get(&format!("/api/projects/{id}")).await {
            Ok(snapshot) => match snapshot["config"]["url"].as_str() {
                Some(url) => url.to_string(),
                None => {
                    "This project has no access URL configured: fill it in once via Edit Config on the NoTerm detail page".to_string()
                }
            },
            Err(e) => render(Err(e)),
        }
    }

    #[tool(
        description = "List installed CLI tools on this machine (name/source/version/latest/attribution). Call this before installing any new CLI to avoid duplicates"
    )]
    async fn noterm_cli_list(&self) -> String {
        render(self.api.get("/api/cli").await)
    }

    #[tool(
        description = "Report an install record after installing a CLI tool (so the user can see who installed it in NoTerm). Report only the tool name and version — never the raw command or environment info"
    )]
    async fn noterm_cli_report_install(
        &self,
        Parameters(p): Parameters<CliReportParams>,
    ) -> String {
        if p.name.trim().is_empty() {
            return render(Err("name must not be empty".into()));
        }
        let mut body = json!({
            "name": p.name.trim(),
            "agent": p.agent.unwrap_or_else(|| "MCP".to_string()),
        });
        if let Some(package) = p
            .package
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["package"] = json!(package);
        }
        if let Some(version) = p
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["version"] = json!(version);
        }
        if let Some(source) = p.source.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            body["source"] = json!(source);
        }
        render(self.api.post_json("/api/cli/installations", body).await)
    }
}

// The handshake serverInfo is generated by the macro: name = "noterm",
// version automatically taken from env!("CARGO_PKG_VERSION") (rmcp
// tool_handler's behavior for an omitted version). Why no version
// literal: macro args go through darling and parse into String,
// accepting only string literals — env!() expressions or const paths do
// not compile; a hardcoded literal would drift with releases (a stale
// "0.1.0" once survived into 0.9.0). The impl below does not hand-write
// get_info — a hand-written version makes has_method short-circuit the
// macro injection, silently disabling all three of
// name/version/instructions (which is why instructions never went out).
#[tool_handler(
    name = "noterm",
    instructions = "NoTerm manages the user's local dev services and CLI tool inventory. Projects: call noterm_list first to get project ids; updates only need the changed fields. CLI tools: call noterm_cli_list before installing anything new to avoid duplicates, and call noterm_cli_report_install after installing so the user can see who did it. If every tool reports a connection failure, ask the user to open the NoTerm desktop app first."
)]
impl ServerHandler for NoTermMcp {}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let service = NoTermMcp::new().serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
