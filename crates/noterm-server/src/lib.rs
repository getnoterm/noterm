//! NoTerm local HTTP API layer: Agents / curl / `noterm-mcp` drive the
//! engine through it.
//!
//! Architecture iron rule (AGENTS.md / dev plan Phase 2 top decision):
//! `noterm-mcp` is a thin client, the Engine instance inside the GUI
//! process is the single state authority, and this crate is its outward
//! channel. Tauri-independent (pure Rust + axum) so the GUI shell and
//! future headless hosts can mount the same implementation.
//!
//! Security surface (beyond binding 127.0.0.1 only — three extra lines of
//! defense):
//! - Origin/Referer present but not whitelisted → 403 (a malicious page
//!   cannot fetch in cross-site);
//! - the token is only honored in the custom header `x-noterm-token`;
//!   URL parameters and cookies never work (browsers attach cookies
//!   automatically, which would defeat the protection);
//! - the token file is persisted 0600, readable by the local user only.

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use noterm_engine::{Actor, Engine, ProjectConfig};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast;

pub mod cli_registry;

/// Default listen port (overridable via the `NOTERM_API_PORT` env var)
pub const DEFAULT_PORT: u16 = 19858;

const TOKEN_HEADER: &str = "x-noterm-token";

/// Browser origins allowed to call in (the GUI shell itself). curl /
/// Agents send no Origin and pass naturally.
const ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
];

/// Shared state injected by the GUI shell
#[derive(Clone)]
pub struct ApiState {
    engine: Arc<Engine>,
    token: Arc<str>,
    /// Registry client for latest-version queries (networking lives only
    /// here; tests/mirrors can swap the base)
    registry: Arc<cli_registry::Registry>,
}

// ---------- Unified response shape ----------

#[derive(serde::Serialize)]
struct ApiErrorBody {
    ok: bool,
    error: ApiError,
}

#[derive(serde::Serialize)]
struct ApiError {
    code: &'static str,
    message: String,
}

fn ok<T: serde::Serialize>(data: T) -> Response {
    Json(json!({ "ok": true, "data": data })).into_response()
}

fn err(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    (
        status,
        Json(ApiErrorBody {
            ok: false,
            error: ApiError {
                code,
                message: message.into(),
            },
        }),
    )
        .into_response()
}

fn engine_err(e: noterm_engine::EngineError) -> Response {
    use noterm_engine::EngineError;
    let (status, code) = match &e {
        EngineError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        EngineError::AlreadyRunning | EngineError::NotRunning | EngineError::Starting => {
            (StatusCode::CONFLICT, "conflict")
        }
        // An id collision is a conflict, not "not found" — 404 would
        // mislead the caller into thinking their project vanished
        EngineError::IdExists(_) => (StatusCode::CONFLICT, "id_exists"),
        EngineError::Spawn(_) => (StatusCode::BAD_REQUEST, "invalid_input"),
        EngineError::Io(_) | EngineError::Json(_) => {
            (StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    };
    err(status, code, e.to_string())
}

// ---------- Auth and cross-site protection ----------

/// Whether the origin is whitelisted. Uses a safe prefix match for values
/// that carry a path like Referer: `http://localhost:1420/xxx` passes,
/// `http://localhost:1420.evil.com` is rejected.
fn origin_allowed(value: &str) -> bool {
    ALLOWED_ORIGINS.iter().any(|o| {
        value
            .strip_prefix(o)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
    })
}

async fn auth_middleware(
    State(state): State<ApiState>,
    headers: HeaderMap,
    request: Request,
    next: Next,
) -> Response {
    // Cross-site protection: browsers attach Origin/Referer automatically;
    // non-whitelisted origins are rejected outright. curl / Agents (no
    // browser semantics) send none of these headers and pass naturally.
    for key in ["origin", "referer"] {
        if let Some(value) = headers.get(key).and_then(|v| v.to_str().ok())
            && !origin_allowed(value)
        {
            return err(
                StatusCode::FORBIDDEN,
                "cross_site_origin",
                format!("unexpected origin: {value}"),
            );
        }
    }

    // Token auth: only the custom header is honored (never URL parameters
    // or cookies)
    let provided = headers.get(TOKEN_HEADER).and_then(|v| v.to_str().ok());
    match provided {
        Some(t) if t == state.token.as_ref() => next.run(request).await,
        _ => err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            format!("missing or invalid {TOKEN_HEADER} header"),
        ),
    }
}

// ---------- Routes and handlers ----------

/// Assemble the API router. `engine` is the single state authority;
/// `token` is the local token.
pub fn build_router(engine: Arc<Engine>, token: String) -> Router {
    let state = ApiState {
        engine,
        token: token.into(),
        registry: Arc::new(cli_registry::Registry::from_env()),
    };
    Router::new()
        .route("/api/status", get(status))
        .route("/api/projects", get(list_projects).post(add_project))
        .route(
            "/api/projects/{id}",
            get(get_project).put(update_project).delete(remove_project),
        )
        .route("/api/projects/{id}/start", post(start_project))
        .route("/api/projects/{id}/stop", post(stop_project))
        .route("/api/projects/{id}/restart", post(restart_project))
        .route("/api/projects/{id}/logs", get(tail_logs))
        .route("/api/projects/{id}/live", get(live_detail))
        .route("/api/ws", get(ws_upgrade))
        .route("/api/cli", get(cli_list))
        .route("/api/cli/scan", post(cli_scan))
        .route("/api/cli/check-updates", post(cli_check_updates))
        .route("/api/cli/installations", post(cli_report_install))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        .with_state(state)
}

async fn status(State(state): State<ApiState>) -> Response {
    ok(json!({
        "engine": noterm_engine::engine_info(),
        "projects": state.engine.list().len(),
    }))
}

async fn list_projects(State(state): State<ApiState>) -> Response {
    ok(state.engine.list())
}

async fn get_project(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.engine.list().into_iter().find(|s| s.config.id == id) {
        Some(snapshot) => ok(snapshot),
        None => err(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("project not found: {id}"),
        ),
    }
}

async fn add_project(
    State(state): State<ApiState>,
    payload: Result<Json<ProjectConfig>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(config) = match payload {
        Ok(p) => p,
        Err(rej) => return err(StatusCode::BAD_REQUEST, "invalid_body", rej.body_text()),
    };
    match state.engine.add_project(config).await {
        Ok(id) => ok(json!({ "id": id })),
        Err(e) => engine_err(e),
    }
}

async fn update_project(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    payload: Result<Json<ProjectConfig>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(mut config) = match payload {
        Ok(p) => p,
        Err(rej) => return err(StatusCode::BAD_REQUEST, "invalid_body", rej.body_text()),
    };
    // The id in the path is authoritative: prevents a smuggled body id
    // from overwriting someone else's project
    config.id = id;
    match state.engine.update_project(config).await {
        Ok(()) => ok(json!({ "updated": true })),
        Err(e) => engine_err(e),
    }
}

async fn remove_project(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.engine.remove_project(&id).await {
        Ok(()) => ok(json!({ "removed": true })),
        Err(e) => engine_err(e),
    }
}

/// Actor attribution: the MCP thin client identifies itself with
/// `x-noterm-client: mcp`; every other API caller (curl / Agent scripts)
/// counts as api. The activity timeline uses this to tell humans from
/// machines.
fn actor_from_headers(headers: &HeaderMap) -> Actor {
    match headers.get("x-noterm-client").and_then(|v| v.to_str().ok()) {
        Some("mcp") => Actor::Mcp,
        _ => Actor::Api,
    }
}

async fn start_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match state.engine.start(&id, actor_from_headers(&headers)).await {
        Ok(st) => ok(st),
        Err(e) => engine_err(e),
    }
}

async fn stop_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match state.engine.stop(&id, actor_from_headers(&headers)).await {
        Ok(st) => ok(st),
        Err(e) => engine_err(e),
    }
}

async fn restart_project(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    match state
        .engine
        .restart(&id, actor_from_headers(&headers))
        .await
    {
        Ok(st) => ok(st),
        Err(e) => engine_err(e),
    }
}

/// Live-health backfill: resource sample ring / process tree / probe
/// ring / recent events (directly readable by Agents)
async fn live_detail(State(state): State<ApiState>, Path(id): Path<String>) -> Response {
    match state.engine.live_detail(&id) {
        Ok(detail) => ok(detail),
        Err(e) => engine_err(e),
    }
}

#[derive(Deserialize)]
struct LogsQuery {
    n: Option<u32>,
}

async fn tail_logs(
    State(state): State<ApiState>,
    Path(id): Path<String>,
    Query(q): Query<LogsQuery>,
) -> Response {
    match state
        .engine
        .tail_logs(&id, q.n.unwrap_or(200).min(2000) as usize)
    {
        Ok(lines) => ok(lines),
        Err(e) => engine_err(e),
    }
}

// ---------- CLI tool inventory domain (a parallel domain; the engine stays the state authority — this layer is only transport and networking) ----------

async fn cli_list(State(state): State<ApiState>) -> Response {
    ok(state.engine.cli_snapshot())
}

/// Trigger a background rescan (async task, reentrancy-guarded; results
/// broadcast via cli-event)
async fn cli_scan(State(state): State<ApiState>) -> Response {
    if state.engine.cli_scanning() {
        return ok(json!({ "started": false, "reason": "scanning" }));
    }
    let engine = Arc::clone(&state.engine);
    tokio::spawn(async move {
        engine.run_cli_scan().await;
    });
    ok(json!({ "started": true }))
}

#[derive(Default, Deserialize)]
struct CliCheckBody {
    /// Check only these identity keys; default = all (compatible with
    /// older callers that send no body)
    #[serde(default)]
    keys: Option<Vec<String>>,
}

/// Query tools' latest versions (registry → engine set_latest → cli-event
/// broadcast). The body may optionally carry `keys` (identity key list)
/// to check a subset; the default checks all. Fire-and-forget async;
/// results arrive over the existing event channel.
async fn cli_check_updates(
    State(state): State<ApiState>,
    body: Option<Json<CliCheckBody>>,
) -> Response {
    let keys = body.map(|Json(b)| b.keys).unwrap_or_default();
    let engine = Arc::clone(&state.engine);
    let registry = Arc::clone(&state.registry);
    tokio::spawn(async move {
        // The HTTP entry is throttled (agents repeatedly triggering must
        // not blow through GitHub rate limits); GUI manual checks go
        // through the Tauri command unthrottled
        check_latest_once(&engine, &registry, keys.as_deref(), false).await;
    });
    ok(json!({ "started": true }))
}

/// One round of latest-version checks: grouped by **version source**
/// (VersionSource, decoupled from install source), results written back
/// into the engine. **Only deterministic answers are written** (semantics
/// in cli_registry::FetchOutcome): found → Some(version); confirmed
/// absent (an explicit negative like 404) → None (an explicit overwrite —
/// "no update source" is an honest state once rechecked). **Keys whose
/// query failed are not written** — the engine's old latest and old
/// checked_at stay as-is, so TTL cannot lock a failed tool out of the
/// next recheck (one Wi-Fi hiccup must not erase a known latest into
/// "unchecked"). `keys` filters to specific tools (single-tool entry);
/// None = all. With `force=false` (HTTP/agent triggered) a TTL throttle
/// applies: tools checked within the last 6h are skipped — GitHub's
/// unauthenticated limit is 60/hour/IP and the bulk endpoint must not
/// fire the full set every time; GUI manual checks pass force=true and
/// are exempt (clear user intent, acceptable one-off cost).
pub async fn check_latest_once(
    engine: &Arc<Engine>,
    registry: &Arc<cli_registry::Registry>,
    keys: Option<&[String]>,
    force: bool,
) {
    const LATEST_TTL_MS: u64 = 6 * 3600 * 1000;
    let snapshot = engine.cli_snapshot();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // Version source → {ident (package/repo) → identity keys}: parsing has
    // a single home in the engine (the snapshot carries
    // version_source/source_ident; the priorities after the GitHub
    // demotion rerank live in status::version_source — the server no
    // longer guesses from CliSource/repo_url itself)
    let mut by_target: HashMap<noterm_engine::VersionSource, HashMap<String, Vec<String>>> =
        HashMap::new();
    for entry in &snapshot.tools {
        if keys.is_some_and(|ks| !ks.contains(&entry.tool.key)) {
            continue;
        }
        if !force
            && entry
                .tool
                .checked_at_ms
                .is_some_and(|at| now.saturating_sub(at) < LATEST_TTL_MS)
        {
            continue;
        }
        let Some(target) = entry.version_source.clone() else {
            continue;
        };
        let Some(ident) = entry.source_ident.clone().filter(|i| !i.trim().is_empty()) else {
            continue;
        };
        by_target
            .entry(target)
            .or_default()
            .entry(ident)
            .or_default()
            .push(entry.tool.key.clone());
    }
    let mut latest: HashMap<String, noterm_engine::CliRegistryMeta> = HashMap::new();
    // Inter-group concurrency too (bounded): every GitRepo target is its
    // own group, and awaiting groups serially can drag a full check into
    // minutes when there are many curl-installed tools (worst case per
    // group: 5s API + 10s ls-remote). Same concurrency view as
    // bounded_fetch within a source: at most 4 requests in flight
    // outward.
    const GROUP_CONCURRENCY: usize = 4;
    let mut set = tokio::task::JoinSet::new();
    for (target, ident_map) in by_target {
        let registry = Arc::clone(registry);
        let idents: Vec<String> = ident_map.keys().cloned().collect();
        set.spawn(async move {
            let found = registry.fetch_latest(&target, &idents).await;
            (ident_map, found)
        });
        while set.len() >= GROUP_CONCURRENCY {
            if let Some(Ok((ident_map, found))) = set.join_next().await {
                merge_latest(&mut latest, ident_map, found);
            }
        }
    }
    while let Some(joined) = set.join_next().await {
        if let Ok((ident_map, found)) = joined {
            merge_latest(&mut latest, ident_map, found);
        }
    }
    if !latest.is_empty() {
        engine.set_cli_meta(latest);
    }
}

/// Merge one group's results into the write set: idents that failed
/// (absent from the result map) are skipped outright — old latest and old
/// checked_at stay as-is and the next check retries them naturally.
/// Found metadata is converted field by field into engine write values:
/// None for description/license means "not obtained this round" (the
/// engine keeps the old value); a 404 (confirmed absent) affects only
/// latest.
fn merge_latest(
    latest: &mut HashMap<String, noterm_engine::CliRegistryMeta>,
    ident_map: HashMap<String, Vec<String>>,
    found: HashMap<String, Option<cli_registry::PackageMeta>>,
) {
    for (ident, tool_keys) in ident_map {
        let Some(value) = found.get(&ident) else {
            continue;
        };
        for key in tool_keys {
            latest.insert(
                key,
                match value {
                    Some(pm) => noterm_engine::CliRegistryMeta {
                        latest: Some(pm.version.clone()),
                        description: pm.description.clone(),
                        license: pm.license.clone(),
                        // Version history shares the truth source and
                        // batch with latest: written (overwritten) when
                        // found; the 404 branch's default() history=None
                        // also overwrites — keeping an old timeline when
                        // the source is gone or never existed would be
                        // lying
                        history: pm.history.clone(),
                    },
                    None => noterm_engine::CliRegistryMeta::default(),
                },
            );
        }
    }
}

#[derive(Deserialize)]
struct CliInstallReport {
    name: String,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    agent: Option<String>,
}

/// Agent install report (closes the MCP loop): writes only an attribution
/// record, no system mutations of any kind. `agent` defaults to "api";
/// reported fields are minimal (no raw commands or environment
/// snapshots). Fields are trimmed server-side (same treatment as the MCP
/// path) and length-capped (a token holder must not be able to persist
/// arbitrary-length strings into the cache archive and the UI).
async fn cli_report_install(
    State(state): State<ApiState>,
    payload: Result<Json<CliInstallReport>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Json(report) = match payload {
        Ok(p) => p,
        Err(rej) => return err(StatusCode::BAD_REQUEST, "invalid_body", rej.body_text()),
    };
    /// Reason for field-normalization failure (a small enum — a Result's
    /// Err variant should not carry a whole Response)
    #[derive(Clone, Copy)]
    enum FieldError {
        Empty,
        TooLong,
    }
    impl FieldError {
        fn response(self) -> Response {
            match self {
                Self::Empty => err(
                    StatusCode::BAD_REQUEST,
                    "invalid_input",
                    "name must not be empty",
                ),
                Self::TooLong => err(
                    StatusCode::BAD_REQUEST,
                    "invalid_input",
                    "field too long (max 256 characters)",
                ),
            }
        }
    }
    /// Required field: 1..=256 chars after trim (identifiers are short
    /// text, 256 is generous; overlong values are rejected, not
    /// truncated — a truncated package name would claim the wrong tool)
    fn norm_required(value: &str) -> Result<String, FieldError> {
        const MAX: usize = 256;
        let t = value.trim();
        if t.is_empty() {
            Err(FieldError::Empty)
        } else if t.len() > MAX {
            Err(FieldError::TooLong)
        } else {
            Ok(t.to_string())
        }
    }
    /// Optional field: whitespace normalizes to None; otherwise the same
    /// length cap as required fields
    fn norm_optional(value: Option<&str>) -> Result<Option<String>, FieldError> {
        match value.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(None),
            Some(s) if s.len() <= 256 => Ok(Some(s.to_string())),
            Some(_) => Err(FieldError::TooLong),
        }
    }
    let name = match norm_required(&report.name) {
        Ok(v) => v,
        Err(e) => return e.response(),
    };
    let (package, version) = match (
        norm_optional(report.package.as_deref()),
        norm_optional(report.version.as_deref()),
    ) {
        (Ok(p), Ok(v)) => (p, v),
        (Err(e), _) | (_, Err(e)) => return e.response(),
    };
    let agent = match norm_optional(report.agent.as_deref()) {
        Ok(v) => v.unwrap_or_else(|| "api".to_string()),
        Err(e) => return e.response(),
    };
    let attribution =
        state
            .engine
            .report_cli_install(&name, package.as_deref(), version.as_deref(), &agent);
    ok(json!({ "recorded": true, "attribution": attribution, "source_hint": report.source }))
}

// ---------- WebSocket push ----------

/// On connect, push the current full snapshot, then incremental status
/// changes (service-event) and log lines (service-log). Auth reuses the
/// same middleware layer (the handshake request must pass the token /
/// Origin checks before the upgrade is allowed).
async fn ws_upgrade(State(state): State<ApiState>, websocket: WebSocketUpgrade) -> Response {
    websocket.on_upgrade(move |socket| ws_forward(state, socket))
}

async fn ws_forward(state: ApiState, mut socket: WebSocket) {
    // Subscribe first, snapshot second: the other order puts a network
    // await between snapshot and subscription, and status changes inside
    // that window are lost to the client forever (a quiet service's last
    // flip would never be corrected by a later event). The cost of
    // subscribing first is at most events the snapshot already contains —
    // ServiceState.seq is monotonic, so the client just drops out-of-order
    // messages by seq.
    let mut events = state.engine.subscribe_events();
    let mut logs = state.engine.subscribe_logs();
    let mut configs = state.engine.subscribe_config_events();
    let mut cli_events = state.engine.subscribe_cli_events();
    let mut projects = state.engine.subscribe_projects_changed();

    // First frame: the current full snapshot, so the client need not
    // fetch the list first
    let snapshot = json!({ "type": "snapshot", "payload": state.engine.list() });
    if socket
        .send(Message::text(snapshot.to_string()))
        .await
        .is_err()
    {
        return;
    }

    let mut ping = tokio::time::interval(std::time::Duration::from_secs(30));
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The interval's first tick completes immediately: consume it so we
    // don't ping right after the handshake
    ping.tick().await;

    loop {
        tokio::select! {
            changed = projects.recv() => {
                if matches!(changed, Err(broadcast::error::RecvError::Closed)) {
                    break;
                }
                // Config add/remove/edit keeps the full-snapshot message;
                // backlog recovery also goes through the current snapshot.
                let snapshot = json!({ "type": "snapshot", "payload": state.engine.list() });
                if socket.send(Message::text(snapshot.to_string())).await.is_err() {
                    break;
                }
            }
            // Half-open connection self-healing: a quiet service may have
            // nothing to push for a long time; periodic pings make send
            // fail when the peer dies so the connection is reclaimed
            // promptly (browsers/reqwest auto-pong)
            _ = ping.tick() => {
                if socket.send(Message::Ping(vec![].into())).await.is_err() {
                    break;
                }
            }
            ev = events.recv() => match ev {
                Ok(ev) => {
                    let msg = json!({ "type": "service-event", "payload": ev });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                // Broadcast backlog: drop and continue; clients self-heal
                // by fetching in full over HTTP
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            lg = logs.recv() => match lg {
                Ok(lg) => {
                    let msg = json!({ "type": "service-log", "payload": lg });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            cfg = configs.recv() => match cfg {
                Ok(cfg) => {
                    let msg = json!({ "type": "service-config", "payload": cfg });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            ce = cli_events.recv() => match ce {
                Ok(ce) => {
                    // CLI inventory events: the payload carries only seq;
                    // consumers fetch GET /api/cli in full
                    let msg = json!({ "type": "cli-event", "payload": ce });
                    if socket.send(Message::text(msg.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                // axum answers Ping automatically; Pong and data frames do
                // not end the push connection.
                Some(Ok(_)) => {},
            },
        }
    }
}

// ---------- Token management and host helpers ----------

/// Generate a 256-bit random token (prefers /dev/urandom; on failure
/// falls back to time entropy, which on macOS is essentially never
/// reached. Random-source semantics in
/// noterm_engine::random_bytes_or_time: never half-random half-zero)
pub fn generate_token() -> String {
    let buf = noterm_engine::random_bytes_or_time::<32>();
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Overwrite the token file (0600, readable by the local user only).
/// Called after the GUI resets the token; the noterm-mcp binary picks up
/// the new value the next time it starts.
pub fn write_token(path: &std::path::Path, token: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(token.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, token)?;
    Ok(())
}

/// Read or create the token file (0600, readable by the local user only).
/// The token is stable across restarts, so configuring an Agent / MCP
/// once works long-term.
pub fn load_or_create_token(path: &std::path::Path) -> std::io::Result<String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let token = generate_token();
    write_token(path, &token)?;
    Ok(token)
}

/// Bind 127.0.0.1 and serve (called in a background task by the GUI
/// shell / headless hosts)
pub async fn serve(router: Router, port: u16) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(listener, router)
        .await
        .map_err(|e| std::io::Error::other(format!("HTTP server exited with error: {e}")))
}
