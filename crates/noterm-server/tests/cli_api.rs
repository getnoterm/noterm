//! CLI-domain integration tests: endpoint security surface, the install-report
//! loop, and registry adapters (local stubs, no real network).

use std::sync::Arc;

use axum::{Router, routing::get};
use noterm_engine::{Engine, VersionSource};
use noterm_server::{build_router, check_latest_once, cli_registry::Registry};
use serde_json::{Value, json};
use tower::ServiceExt;

const TOKEN: &str = "test-token";

fn app() -> Router {
    build_router(Arc::new(Engine::new(None)), TOKEN.to_string())
}

/// Call against one shared app instance (stateful flow: report → query must
/// share the engine)
async fn call_on(
    app: &Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (axum::http::StatusCode, Value) {
    let mut builder = axum::http::Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("x-noterm-token", t);
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(axum::body::Body::from(
            body.map(|v| v.to_string()).unwrap_or_default(),
        ))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

async fn call(
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (axum::http::StatusCode, Value) {
    call_on(&app(), method, uri, token, body).await
}

/// A three-source registry stub (a real listening port; no external network)
async fn spawn_registry_stub() -> String {
    async fn npm_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        // Full registry-doc shape (latest comes from dist-tags; time feeds version history)
        axum::Json(json!({
            "dist-tags": { "latest": "9.9.9" },
            "description": "demo tool",
            "license": "MIT",
            "time": {
                "created": "2020-01-01T00:00:00.000Z",
                "9.9.8": "2026-09-01T00:00:00.000Z",
                "9.9.9": "2026-09-20T00:00:00.000Z",
                "modified": "2026-09-20T00:00:00.000Z"
            }
        }))
    }
    async fn crates_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(json!({
            "crate": { "max_stable_version": "1.2.3", "description": "a crate", "license": "Apache-2.0" },
            "versions": [
                { "num": "1.1.0", "created_at": "2026-08-01T00:00:00.000Z" },
                { "num": "1.2.3", "created_at": "2026-09-10T00:00:00.000Z" }
            ]
        }))
    }
    async fn brew_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        axum::Json(
            json!({ "versions": { "stable": "4.5.6" }, "desc": "a formula", "license": "MIT" }),
        )
    }
    async fn cask_latest(
        axum::extract::Path(_pkg): axum::extract::Path<String>,
    ) -> axum::Json<Value> {
        // Comma-repackaged version form (a real musescore case)
        axum::Json(json!({ "version": "4.8.0.123,4.8.0" }))
    }
    let app = Router::new()
        .route("/npm/{pkg}", get(npm_latest))
        .route("/crates/{pkg}", get(crates_latest))
        .route("/formula/{pkg}", get(brew_latest))
        .route("/cask/{pkg}", get(cask_latest));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn cli_requires_token() {
    let (status, body) = call("GET", "/api/cli", None, None).await;
    assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"]["code"], json!("unauthorized"));
}

#[tokio::test]
async fn install_report_creates_agent_attribution() {
    // Report → immediately visible in the inventory (the MCP loop; one shared
    // app instance)
    let shared = app();
    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({
            "name": "newcli",
            "package": "newcli",
            "version": "0.1.0",
            "agent": "Claude Code"
        })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["data"]["recorded"], json!(true));
    assert_eq!(body["data"]["attribution"]["kind"], json!("agent"));
    assert_eq!(body["data"]["attribution"]["agent"], json!("Claude Code"));

    let (status, list) = call_on(&shared, "GET", "/api/cli", Some(TOKEN), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let tools = list["data"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["tool"]["name"], json!("newcli"));
    assert_eq!(tools[0]["tool"]["version"], json!("0.1.0"));
    assert_eq!(tools[0]["tool"]["attribution"]["kind"], json!("agent"));
    // Just reported (installed_at = now) → no update source (unknown), no
    // status to state
    assert_eq!(tools[0]["status"], Value::Null);
}

#[tokio::test]
async fn install_report_validates_name() {
    let (status, body) = call(
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({ "name": "  " })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], json!("invalid_input"));
}

#[tokio::test]
async fn registry_adapters_query_stub() {
    let base = spawn_registry_stub().await;
    let registry = Registry::with_bases(
        format!("{base}/npm"),
        format!("{base}/crates"),
        format!("{base}/formula"),
    );
    // The dispatch key is the version source (decoupled from install source):
    // npm/pnpm/bun/npx all go through NpmRegistry; the adapter also parses
    // description/license, with field shapes per each endpoint's real responses
    let npm = registry
        .fetch_latest(&VersionSource::NpmRegistry, &["foo".to_string()])
        .await;
    let npm_meta = npm.get("foo").cloned().flatten().unwrap();
    assert_eq!(npm_meta.version, "9.9.9");
    assert_eq!(npm_meta.description.as_deref(), Some("demo tool"));
    assert_eq!(npm_meta.license.as_deref(), Some("MIT"));
    // Version history: the time object → meta keys excluded, newest first
    let hist = npm_meta
        .history
        .expect("an npm doc with time yields history");
    assert_eq!(hist.len(), 2);
    assert_eq!(hist[0].version, "9.9.9");
    assert_eq!(hist[1].version, "9.9.8");
    assert!(hist[0].iso_time.starts_with("2026-09-20"));
    let cargo = registry
        .fetch_latest(&VersionSource::CratesIo, &["bar".to_string()])
        .await;
    let cargo_meta = cargo.get("bar").cloned().flatten().unwrap();
    assert_eq!(cargo_meta.version, "1.2.3");
    assert_eq!(cargo_meta.description.as_deref(), Some("a crate"));
    assert_eq!(cargo_meta.license.as_deref(), Some("Apache-2.0"));
    let hist = cargo_meta
        .history
        .expect("the crates versions array yields history");
    assert_eq!(hist[0].version, "1.2.3", "newest by created_at first");
    assert_eq!(hist[1].version, "1.1.0");
    let brew = registry
        .fetch_latest(&VersionSource::BrewApi, &["gh".to_string()])
        .await;
    let brew_meta = brew.get("gh").cloned().flatten().unwrap();
    assert_eq!(brew_meta.version, "4.5.6");
    assert_eq!(brew_meta.description.as_deref(), Some("a formula"));
    assert_eq!(brew_meta.license.as_deref(), Some("MIT"));
    // Degradation table: the brew formula/cask APIs expose no per-release
    // timestamps → history is always None (the frontend renders no timeline —
    // install time must not impersonate release time)
    assert_eq!(brew_meta.history, None);
    // Casks go through the sister endpoint, with comma-repacked versions
    // normalized (same policy as the scanner); the cask API has no
    // desc/license fields → None (the engine keeps old values)
    let cask = registry
        .fetch_latest(&VersionSource::BrewCaskApi, &["musescore".to_string()])
        .await;
    let cask_meta = cask.get("musescore").cloned().flatten().unwrap();
    assert_eq!(cask_meta.version, "4.8.0.123");
    assert_eq!(cask_meta.description, None);
    assert_eq!(cask_meta.license, None);
    assert_eq!(
        cask_meta.history, None,
        "casks have no per-release times; degrade honestly"
    );
    // Tools with no version source (standalone without a repo URL) have
    // version_source None at the engine level and never reach query dispatch —
    // "not found" cannot happen at the registry layer
}

/// npm oversized-packument fallback chain (regression lock): a full doc over
/// the 2MB cap (typescript ≈15.7MB / vite ≈39MB / @angular/cli ≈3.3MB,
/// measured against registry.npmjs.org) → a second `GET /<pkg>/latest`
/// request for latest + description/license, with history=None (honest
/// degradation, no fake timeline); if /latest also fails → absent, keep the
/// old value; the small-package full-doc path must not regress
#[tokio::test]
async fn npm_oversized_packument_falls_back_to_latest() {
    use axum::response::{IntoResponse, Response};

    async fn npm_doc(axum::extract::Path(pkg): axum::extract::Path<String>) -> Response {
        match pkg.as_str() {
            // Content-Length is automatically the body length: 2MB+1 already
            // exceeds read_body_capped's cap (MAX_BODY_BYTES = 2MB), so the
            // client gives up at the Content-Length check
            "huge" | "hugebroken" => vec![b'x'; 2 * 1024 * 1024 + 1].into_response(),
            _ => axum::Json(json!({
                "dist-tags": { "latest": "9.9.9" },
                "description": "small tool",
                "license": "MIT",
                "time": {
                    "9.9.9": "2026-09-20T00:00:00.000Z",
                    "9.9.8": "2026-09-01T00:00:00.000Z"
                }
            }))
            .into_response(),
        }
    }
    async fn npm_latest_doc(axum::extract::Path(pkg): axum::extract::Path<String>) -> Response {
        match pkg.as_str() {
            // The full doc already 200'd, proving the package exists: a 5xx
            // on /latest counts as failure (absent, keep old), never as
            // "confirmed nonexistent"
            "hugebroken" => (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "boom".to_string(),
            )
                .into_response(),
            _ => axum::Json(json!({
                "version": "5.9.3",
                "description": "TypeScript is a language for application scale JavaScript",
                "license": "Apache-2.0"
            }))
            .into_response(),
        }
    }
    let app = Router::new()
        .route("/npm/{pkg}", get(npm_doc))
        .route("/npm/{pkg}/latest", get(npm_latest_doc));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    );
    let found = registry
        .fetch_latest(
            &VersionSource::NpmRegistry,
            &[
                "huge".to_string(),
                "hugebroken".to_string(),
                "small".to_string(),
            ],
        )
        .await;
    // Over the cap → /latest fallback: latest + description/license obtained,
    // history honestly None
    let huge = found
        .get("huge")
        .cloned()
        .flatten()
        .expect("the over-cap /latest fallback yields a definite answer");
    assert_eq!(huge.version, "5.9.3");
    assert_eq!(
        huge.description.as_deref(),
        Some("TypeScript is a language for application scale JavaScript")
    );
    assert_eq!(huge.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(
        huge.history, None,
        "/latest has no time object → no fake timeline"
    );
    // The fallback channel failing too → absent (upper layer keeps old)
    assert_eq!(
        found.get("hugebroken"),
        None,
        "fallback failure stays absent; old value kept"
    );
    // A normal small package: the full-doc path does not regress (time history parsed as usual)
    let small = found
        .get("small")
        .cloned()
        .flatten()
        .expect("small packages take the full-doc main path");
    assert_eq!(small.version, "9.9.9");
    assert_eq!(small.description.as_deref(), Some("small tool"));
    assert_eq!(
        small
            .history
            .expect("the small package's time object parses as usual")
            .len(),
        2
    );
}

#[tokio::test]
async fn check_updates_accepts_optional_keys_body() {
    // Both no body (legacy callers/MCP) and keys (single-tool check) are
    // accepted; the actual network query is a spawned background task and
    // does not block the response
    let (status, body) = call("POST", "/api/cli/check-updates", Some(TOKEN), None).await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["data"]["started"], json!(true));

    let (status, body) = call(
        "POST",
        "/api/cli/check-updates",
        Some(TOKEN),
        Some(json!({ "keys": ["npm:demo:demo"] })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(body["data"]["started"], json!(true));
}

#[tokio::test]
async fn check_latest_once_skips_unknown_source_and_set_latest_drives_status() {
    // A reported stub has unknown source → check_latest_once does not guess;
    // latest stays unchecked
    let engine = Arc::new(Engine::new(None));
    let base = spawn_registry_stub().await;
    let registry = Arc::new(Registry::with_bases(
        format!("{base}/npm"),
        format!("{base}/crates"),
        format!("{base}/formula"),
    ));
    engine.report_cli_install("x", Some("x"), Some("1.0.0"), "T");
    // force=true (GUI semantics): equivalent without a checked_at; the throttle
    // path has its dedicated test below
    check_latest_once(&engine, &registry, None, true).await;
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.latest, None);
    assert_eq!(snap.tools[0].status, None);

    // The "inform" entry point after the server queries back: writing latest →
    // the state flips to has-update (single-point judgment in the engine)
    let key = snap.tools[0].tool.key.clone();
    engine.set_cli_latest([(key, Some("2.0.0".to_string()))].into());
    let snap2 = engine.cli_snapshot();
    assert_eq!(snap2.tools[0].tool.latest.as_deref(), Some("2.0.0"));
    assert_eq!(
        snap2.tools[0].status,
        Some(noterm_engine::CliStatus::UpdateAvailable)
    );
}

/// Roster agents check for updates via the npm registry (anonymous, immune
/// to GitHub rate limits); the GitHub repository is the fallback. This
/// end-to-end test locks two real-machine shapes: (1) an npm-installed codex
/// (repository backfilled by the scan roster) — the old repo-first
/// implementation would route it to GitHub; (2) a standalone codex (no
/// package semantics) — the roster's npm identity backfills the ident. The
/// GitHub API base points at a route that does not exist on the stub: if the
/// dispatch wrongly takes the GitRepo path, latest comes back absent and the
/// assertion fails (mis-routing is detectable).
#[tokio::test]
async fn check_latest_routes_roster_agents_to_npm_registry() {
    let engine = Arc::new(Engine::new(None));
    let base = spawn_registry_stub().await;
    let registry = Arc::new(
        Registry::with_bases(
            format!("{base}/npm"),
            format!("{base}/crates"),
            format!("{base}/formula"),
        )
        .with_github_api(base.clone()),
    );

    let mk = |key: &str, name: &str, package: Option<&str>| noterm_engine::CliTool {
        key: key.into(),
        name: name.into(),
        path: String::new(),
        source: if package.is_some() {
            noterm_engine::CliSource::Npm
        } else {
            noterm_engine::CliSource::Standalone
        },
        package: package.map(str::to_string),
        bins: None,
        version: Some("9.9.8".into()),
        latest: None,
        checked_at_ms: None,
        repository: Some("https://github.com/openai/codex".into()),
        install_cmd: None,
        installed_at_ms: None,
        cask: false,
        agent_confidence: Some(noterm_engine::AgentConfidence::Known),
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: None,
        license: None,
        version_history: None,
        used_by: None,
        cli_missing: false,
        attribution: noterm_engine::Attribution::unknown(),
    };
    engine.seed_cli_tools([
        mk("npm:@openai/codex:codex", "codex", Some("@openai/codex")),
        mk("bin:codex:/x/bin", "codex", None),
    ]);

    // Single-point snapshot resolution: registry/roster identity wins over the
    // automatic-layer repository
    let snap = engine.cli_snapshot();
    for e in &snap.tools {
        assert_eq!(
            e.version_source,
            Some(noterm_engine::VersionSource::NpmRegistry),
            "{} must go through the npm registry",
            e.tool.key
        );
        assert_eq!(e.source_ident.as_deref(), Some("@openai/codex"));
    }

    // Batched query → write-back (the stub always answers 9.9.9; both shapes
    // share an ident and merge into one query)
    check_latest_once(&engine, &registry, None, true).await;
    let snap = engine.cli_snapshot();
    for e in &snap.tools {
        assert_eq!(
            e.tool.latest.as_deref(),
            Some("9.9.9"),
            "{} update check must be written back via the npm channel",
            e.tool.key
        );
    }
}

/// TTL throttle: HTTP/agent entry points (force=false) skip re-checking for
/// 6h after checked_at — GitHub's unauthenticated limit is 60 req/h/IP and an
/// agent hammering the batch endpoint must not trigger a full run every time;
/// GUI manual checks (force=true, the Tauri command path) are unrestricted
#[tokio::test]
async fn check_latest_once_throttles_http_path_within_ttl() {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    let hits = Arc::new(AtomicUsize::new(0));
    let h = Arc::clone(&hits);
    let app = Router::new().route(
        "/npm/{pkg}",
        get(move |_p: axum::extract::Path<String>| {
            let h = Arc::clone(&h);
            async move {
                h.fetch_add(1, AtomicOrdering::SeqCst);
                axum::Json(json!({ "version": "9.9.9" }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/brew"),
    ));

    let engine = Arc::new(Engine::new(None));
    engine.seed_cli_tool(noterm_engine::CliTool {
        key: "npm:a:a".into(),
        name: "a".into(),
        path: String::new(),
        source: noterm_engine::CliSource::Npm,
        package: Some("a".into()),
        bins: None,
        version: Some("1.0.0".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        installed_at_ms: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: None,
        license: None,
        version_history: None,
        used_by: None,
        cli_missing: false,
        attribution: noterm_engine::Attribution::unknown(),
    });

    // First query under GUI semantics: actually hits the registry
    check_latest_once(&engine, &registry, None, true).await;
    assert_eq!(hits.load(AtomicOrdering::SeqCst), 1);
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.latest.as_deref(), Some("9.9.9"));
    let checked_at = snap.tools[0]
        .tool
        .checked_at_ms
        .expect("a check stamps the time");

    // HTTP-semantics re-check (just checked, inside TTL): skipped — the stub
    // hit count and timestamp stay put
    check_latest_once(&engine, &registry, None, false).await;
    assert_eq!(
        hits.load(AtomicOrdering::SeqCst),
        1,
        "no repeat registry hits within the TTL"
    );
    let snap = engine.cli_snapshot();
    assert_eq!(snap.tools[0].tool.checked_at_ms, Some(checked_at));

    // GUI-semantics re-check: the force semantics always query (timestamp refreshes)
    check_latest_once(&engine, &registry, None, true).await;
    assert_eq!(hits.load(AtomicOrdering::SeqCst), 2);
    assert!(
        engine.cli_snapshot().tools[0].tool.checked_at_ms.unwrap() >= checked_at,
        "a forced check refreshes the timestamp"
    );
}

/// A request with a custom Origin / raw body (the existing call helper takes
/// no extra headers)
async fn raw_call(
    method: &str,
    uri: &str,
    token: Option<&str>,
    origin: Option<&str>,
    body: &str,
) -> (axum::http::StatusCode, Value) {
    let mut builder = axum::http::Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("x-noterm-token", t);
    }
    if let Some(o) = origin {
        builder = builder.header("origin", o);
    }
    if !body.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = app().clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json)
}

/// Cross-site protection covers CLI write endpoints: rejected even with the
/// token — browsers attach Origin automatically, and a hostile page cannot
/// read the custom-header token; this is defense in depth against token leaks
#[tokio::test]
async fn install_report_rejects_cross_site_origin() {
    let (status, body) = raw_call(
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some("https://evil.example"),
        r#"{ "name": "newcli" }"#,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], json!("cross_site_origin"));
}

/// Malformed JSON body → 400 invalid_body (not a 500 or a raw leaking 422)
#[tokio::test]
async fn install_report_malformed_body_rejected() {
    let (status, body) = raw_call(
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        None,
        "{ not json",
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], json!("invalid_body"));
}

/// Report-field normalization: server-side trim (blank names rejected; blank
/// optional fields become None without creating a stub)
#[tokio::test]
async fn install_report_trims_and_caps_fields() {
    let shared = app();
    let (status, _) = call_on(
        &shared,
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({ "name": "  spaced  ", "package": "   ", "agent": "  Bot  " })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let (_, list) = call_on(&shared, "GET", "/api/cli", Some(TOKEN), None).await;
    let tools = list["data"]["tools"].as_array().unwrap();
    assert_eq!(
        tools[0]["tool"]["name"],
        json!("spaced"),
        "name is trimmed before storage"
    );
    assert_eq!(
        tools[0]["tool"]["package"],
        Value::Null,
        "blank optional fields normalize to None"
    );
    assert_eq!(
        tools[0]["tool"]["attribution"]["agent"],
        json!("Bot"),
        "agent is trimmed before storage"
    );

    // Over-long fields rejected (not truncated — a truncated package name
    // claims the wrong tool)
    let long = "x".repeat(257);
    let (status, body) = call_on(
        &shared,
        "POST",
        "/api/cli/installations",
        Some(TOKEN),
        Some(json!({ "name": long })),
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], json!("invalid_input"));
}

/// Registry-layer three-state semantics: 200 = found / 404 = confirmed
/// nonexistent (a None value enters the map) / 5xx = unknown (absent) —
/// check_latest_once above keeps old values accordingly
#[tokio::test]
async fn fetch_latest_three_state_semantics() {
    let app = Router::new().route(
        "/npm/{pkg}",
        get(
            |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                match pkg.as_str() {
                    "bad" => (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "boom".to_string(),
                    ),
                    "gone" => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()),
                    _ => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"9.9.9\"}}".to_string(),
                    ),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    );
    let found = registry
        .fetch_latest(
            &VersionSource::NpmRegistry,
            &["good".to_string(), "bad".to_string(), "gone".to_string()],
        )
        .await;
    assert_eq!(
        found.get("good").cloned().flatten().map(|m| m.version),
        Some("9.9.9".to_string())
    );
    assert_eq!(found.get("bad"), None, "a 5xx failure stays absent");
    assert_eq!(
        found.get("gone"),
        Some(&None),
        "a 404 is a definite negative and must enter the map as None"
    );
}

/// latest three-state semantics (regression lock): 200 → write the new value;
/// 5xx (unknown) → the old latest and old checked_at are kept verbatim (the
/// TTL does not block re-checking); 404 (confirmed nonexistent) → overwritten
/// to None with a fresh timestamp. One network hiccup must not wipe a known
/// latest back to "unchecked"
#[tokio::test]
async fn check_latest_failure_preserves_known_latest() {
    fn npm_tool(key: &str, name: &str, package: &str) -> noterm_engine::CliTool {
        noterm_engine::CliTool {
            key: key.into(),
            name: name.into(),
            path: String::new(),
            source: noterm_engine::CliSource::Npm,
            package: Some(package.into()),
            bins: None,
            version: Some("1.0.0".into()),
            latest: None,
            checked_at_ms: None,
            repository: None,
            install_cmd: None,
            installed_at_ms: None,
            cask: false,
            agent_confidence: None,
            file_size: None,
            code_signed: None,
            login_state: None,
            mcp_servers: None,
            description: None,
            license: None,
            version_history: None,
            used_by: None,
            cli_missing: false,
            attribution: noterm_engine::Attribution::unknown(),
        }
    }

    let app = Router::new().route(
        "/npm/{pkg}",
        get(
            |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                match pkg.as_str() {
                    "bad" => (
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                        "boom".to_string(),
                    ),
                    "gone" => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()),
                    _ => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"9.9.9\"}}".to_string(),
                    ),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    ));

    let engine = Arc::new(Engine::new(None));
    // All at once: seeding one by one would clear the others (apply_scan
    // semantics are "unscanned gets removed")
    engine.seed_cli_tools([
        npm_tool("npm:good:good", "good", "good"),
        npm_tool("npm:bad:bad", "bad", "bad"),
        npm_tool("npm:gone:gone", "gone", "gone"),
    ]);
    // Pre-seed a known latest (simulating a previous successful check)
    engine.set_cli_latest(
        [
            ("npm:bad:bad".to_string(), Some("1.5.0".to_string())),
            ("npm:gone:gone".to_string(), Some("2.0.0".to_string())),
        ]
        .into(),
    );
    let before = engine.cli_snapshot();
    let bad_before = before
        .tools
        .iter()
        .find(|t| t.tool.key == "npm:bad:bad")
        .unwrap()
        .tool
        .checked_at_ms
        .expect("a pre-seeded check stamps the time");

    check_latest_once(&engine, &registry, None, true).await;

    let snap = engine.cli_snapshot();
    let by_key = |k: &str| snap.tools.iter().find(|t| t.tool.key == k).unwrap();
    // 200: normal write
    assert_eq!(
        by_key("npm:good:good").tool.latest.as_deref(),
        Some("9.9.9")
    );
    // 5xx: unknown → old values kept verbatim (both latest and checked_at stay)
    assert_eq!(
        by_key("npm:bad:bad").tool.latest.as_deref(),
        Some("1.5.0"),
        "a transient failure must not clear a known latest"
    );
    assert_eq!(
        by_key("npm:bad:bad").tool.checked_at_ms,
        Some(bad_before),
        "failures stamp no timestamp — the TTL never locks failed tools out of re-checking"
    );
    // 404: confirmed nonexistent → honestly cleared with a fresh timestamp
    assert_eq!(by_key("npm:gone:gone").tool.latest, None);
    assert!(
        by_key("npm:gone:gone").tool.checked_at_ms.unwrap() >= bad_before,
        "a confirmed-nonexistent refreshes the timestamp"
    );
}

/// Registry metadata (description/license) is written into the engine along
/// with the version check; missing fields or failed queries keep old values
/// (the data path for the detail page's description and license rows)
#[tokio::test]
async fn check_latest_once_carries_description_and_license() {
    let app = Router::new().route(
        "/npm/{pkg}",
        get(
            |axum::extract::Path(pkg): axum::extract::Path<String>| async move {
                match pkg.as_str() {
                    // 200 without description/license fields (the real-registry
                    // norm: packages without a description) → the engine keeps
                    // old values
                    "plain" => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"2.0.0\"}}".to_string(),
                    ),
                    _ => (
                        axum::http::StatusCode::OK,
                        "{\"dist-tags\":{\"latest\":\"3.0.0\"},\"description\":\"a tool\",\"license\":\"MIT\"}"
                            .to_string(),
                    ),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(Registry::with_bases(
        format!("http://{addr}/npm"),
        format!("http://{addr}/crates"),
        format!("http://{addr}/formula"),
    ));

    let engine = Arc::new(Engine::new(None));
    let plain = noterm_engine::CliTool {
        key: "npm:plain:plain".into(),
        name: "plain".into(),
        path: String::new(),
        source: noterm_engine::CliSource::Npm,
        package: Some("plain".into()),
        bins: None,
        version: Some("1.0.0".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        installed_at_ms: None,
        cask: false,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: Some("old description".into()),
        license: Some("MIT".into()),
        version_history: None,
        used_by: None,
        cli_missing: false,
        attribution: noterm_engine::Attribution::unknown(),
    };
    let mut rich = plain.clone();
    rich.key = "npm:rich:rich".into();
    rich.name = "rich".into();
    rich.package = Some("rich".into());
    rich.description = None;
    rich.license = None;
    engine.seed_cli_tools([plain, rich]);

    check_latest_once(&engine, &registry, None, true).await;

    let snap = engine.cli_snapshot();
    let by_key = |k: &str| snap.tools.iter().find(|t| t.tool.key == k).unwrap();
    // Found + all fields: version and description/license all written
    let rich = by_key("npm:rich:rich");
    assert_eq!(rich.tool.latest.as_deref(), Some("3.0.0"));
    assert_eq!(rich.tool.description.as_deref(), Some("a tool"));
    assert_eq!(rich.tool.license.as_deref(), Some("MIT"));
    // Found but fields missing: version written, description/license kept
    let plain = by_key("npm:plain:plain");
    assert_eq!(plain.tool.latest.as_deref(), Some("2.0.0"));
    assert_eq!(
        plain.tool.description.as_deref(),
        Some("old description"),
        "missing fields must not clear a known description"
    );
    assert_eq!(plain.tool.license.as_deref(), Some("MIT"));
}

/// Update-source validation loop: once a standalone tool binds a repository
/// via the manual-layer repo_url, a single-tool check dispatches through the
/// GitHost channel (GitHub API stub). Found = the binding is valid (latest
/// written back, state flips to has-update); bound to an unresolvable
/// repository = the result is absent and old values kept — latest and
/// checked_at both untouched, honestly resting at "unchecked" (the frontend's
/// repo-field caption explains "no result after binding"; no new error UI).
#[tokio::test]
async fn repo_url_binding_validates_via_githost_check() {
    // GitHub API stub: o/valid has a release; everything else 404s (a 404
    // would fall back to ls-remote over the real network, so the invalid
    // binding avoids the GitHub form and uses the generic host git.invalid —
    // an RFC 2606 reserved domain, guaranteed DNS failure, stable offline).
    // owner/repo is a two-segment path and axum params don't span slashes, so
    // two segment params are joined back together
    let app = Router::new().route(
        "/repos/{owner}/{repo}/releases/latest",
        get(
            |axum::extract::Path((owner, repo)): axum::extract::Path<(String, String)>| async move {
                match (owner.as_str(), repo.as_str()) {
                    ("o", "valid") => (
                        axum::http::StatusCode::OK,
                        "{\"tag_name\":\"v2.0.0\"}".to_string(),
                    ),
                    _ => (axum::http::StatusCode::NOT_FOUND, "nope".to_string()),
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    let registry = Arc::new(
        Registry::with_bases(
            format!("http://{addr}/npm"),
            format!("http://{addr}/crates"),
            format!("http://{addr}/formula"),
        )
        .with_github_api(format!("http://{addr}")),
    );

    let engine = Arc::new(Engine::new(None));
    let standalone = |key: &str| noterm_engine::CliTool {
        key: key.into(),
        name: "dws".into(),
        path: "/Users/x/.local/bin/dws".into(),
        source: noterm_engine::CliSource::Standalone,
        package: None,
        bins: None,
        version: Some("1.0.0".into()),
        latest: None,
        checked_at_ms: None,
        repository: None,
        install_cmd: None,
        cask: false,
        installed_at_ms: None,
        agent_confidence: None,
        file_size: None,
        code_signed: None,
        login_state: None,
        mcp_servers: None,
        description: None,
        license: None,
        version_history: None,
        used_by: None,
        cli_missing: false,
        attribution: noterm_engine::Attribution::unknown(),
    };
    engine.seed_cli_tools([standalone("bin:dws:dws"), standalone("bin:bad:bad")]);

    // Before binding: standalone with no source → not checkable, no status to state
    let snap = engine.cli_snapshot();
    assert!(
        !snap
            .tools
            .iter()
            .find(|t| t.tool.key == "bin:dws:dws")
            .unwrap()
            .checkable
    );

    // Manual-layer binding (the GUI save-callback semantics: set_user persists repo_url)
    assert!(engine.cli_set_user(
        "bin:dws:dws",
        noterm_engine::CliUserPatch {
            repo_url: Some("github.com/o/valid".into()),
            ..Default::default()
        }
    ));
    assert!(engine.cli_set_user(
        "bin:bad:bad",
        noterm_engine::CliUserPatch {
            repo_url: Some("https://git.invalid/o/none".into()),
            ..Default::default()
        }
    ));

    // Binding grants version tracking: checkable lights up, version source =
    // GitHost (the engine's single-point version_source; the server's dispatch
    // key derives from it)
    let snap = engine.cli_snapshot();
    let dws = snap
        .tools
        .iter()
        .find(|t| t.tool.key == "bin:dws:dws")
        .unwrap();
    assert!(dws.checkable, "checkable after binding");
    assert_eq!(
        noterm_engine::cli::status::version_source(&dws.tool, dws.repo_url.as_deref()),
        Some(VersionSource::GitRepo {
            host: noterm_engine::GitHostKind::GitHub,
            repo: "o/valid".into()
        })
    );

    // Binding as validation: a single-tool check (force=true, GUI semantics)
    // takes the GitHost channel
    check_latest_once(
        &engine,
        &registry,
        Some(&["bin:dws:dws".to_string(), "bin:bad:bad".to_string()]),
        true,
    )
    .await;

    let snap = engine.cli_snapshot();
    let by_key = |k: &str| snap.tools.iter().find(|t| t.tool.key == k).unwrap();
    // Valid binding: latest written back, timestamp refreshed, state flips to
    // has-update (binding validated)
    let dws = by_key("bin:dws:dws");
    assert_eq!(dws.tool.latest.as_deref(), Some("2.0.0"));
    assert!(
        dws.tool.checked_at_ms.is_some(),
        "a valid check stamps the time"
    );
    assert_eq!(dws.status, Some(noterm_engine::CliStatus::UpdateAvailable));
    // Invalid binding: not found = absent, keep old → rests at "unchecked",
    // never pretending to have validated
    let bad = by_key("bin:bad:bad");
    assert_eq!(bad.tool.latest, None);
    assert_eq!(
        bad.tool.checked_at_ms, None,
        "a failure stamps no timestamp"
    );
    assert_eq!(bad.status, Some(noterm_engine::CliStatus::NotChecked));
}
