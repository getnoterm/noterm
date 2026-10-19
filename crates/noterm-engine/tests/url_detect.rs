//! Access-URL detection integration tests: log-parsed URL learning,
//! manual-URL priority (never overwritten), url_auto tracking across
//! restarts, lazy persistence on stop.

use std::sync::Arc;
use std::time::Duration;

use noterm_engine::{ConfigEvent, Engine, ProjectConfig, RestartPolicy, new_id};

/// Simulates a service with perl (prints a 0.0.0.0 URL startup line to
/// stderr, replicating python http.server / Uvicorn's real format). Not
/// python3: CLT cold-start is slow enough to race the test; per-framework
/// format details are covered by url_detect unit tests.
fn url_server_cfg(port: u16) -> ProjectConfig {
    ProjectConfig {
        id: new_id(),
        name: format!("url-t-{port}"),
        note: None,
        path: "/tmp".into(),
        command: format!(
            "perl -e 'print STDERR \"Serving HTTP on 0.0.0.0 port {port} (http://0.0.0.0:{port}/) ...\\n\"; sleep 60'"
        ),
        env: Default::default(),
        url: None,
        url_auto: false,
        no_ui: false,
        restart: RestartPolicy::Never,
        tags: Vec::new(),
        stacks: Vec::new(),
    }
}

#[tokio::test]
async fn learns_url_from_logs_and_persists_on_stop() {
    let store = std::env::temp_dir().join(format!("noterm-test-{}.json", new_id()));
    let engine = Arc::new(Engine::load(store.clone()));
    let mut config_rx = engine.subscribe_config_events();

    let id = engine.add_project(url_server_cfg(8923)).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    // A ConfigEvent broadcast must arrive, with the URL normalized to localhost
    let event: ConfigEvent = tokio::time::timeout(Duration::from_secs(5), config_rx.recv())
        .await
        .expect("no ConfigEvent within the timeout")
        .unwrap();
    assert_eq!(event.project_id, id);
    assert_eq!(event.url.as_deref(), Some("http://localhost:8923"));

    // Visible in the list snapshot too, flagged as auto-detected
    let snapshot = engine
        .list()
        .into_iter()
        .find(|s| s.config.id == id)
        .unwrap();
    assert_eq!(
        snapshot.config.url.as_deref(),
        Some("http://localhost:8923")
    );
    assert!(snapshot.config.url_auto);

    // Stop triggers lazy persistence; the URL survives a reload
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    drop(engine);
    let reloaded = Engine::load(store);
    let snapshot = reloaded
        .list()
        .into_iter()
        .find(|s| s.config.id == id)
        .unwrap();
    assert_eq!(
        snapshot.config.url.as_deref(),
        Some("http://localhost:8923")
    );
    assert!(snapshot.config.url_auto);
}

#[tokio::test]
async fn manual_url_is_never_overwritten() {
    let engine = Engine::new(None);
    let mut config_rx = engine.subscribe_config_events();

    let mut cfg = url_server_cfg(8924);
    cfg.url = Some("http://localhost:9999".into()); // manually set by the user
    cfg.url_auto = false;
    let id = engine.add_project(cfg).await.unwrap();

    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    // Running logs must not change a manual URL nor emit a ConfigEvent
    let state = engine.state_of(&id).unwrap();
    assert_eq!(state.status, noterm_engine::ServiceStatus::Running);
    let no_event = tokio::time::timeout(Duration::from_millis(500), config_rx.recv()).await;
    assert!(
        no_event.is_err(),
        "no ConfigEvent may be emitted while a manual URL exists"
    );

    let snapshot = engine
        .list()
        .into_iter()
        .find(|s| s.config.id == id)
        .unwrap();
    assert_eq!(
        snapshot.config.url.as_deref(),
        Some("http://localhost:9999")
    );
    assert!(!snapshot.config.url_auto);

    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
}

#[tokio::test]
async fn auto_url_tracks_new_port_across_restart() {
    let engine = Engine::new(None);
    let mut config_rx = engine.subscribe_config_events();

    // First start learns port 8925
    let id = engine.add_project(url_server_cfg(8925)).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), config_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.url.as_deref(), Some("http://localhost:8925"));
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    let _ = config_rx.try_recv();

    // Second start of the same project on a different port (url_auto=true must track it)
    let mut cfg = url_server_cfg(8926);
    cfg.id = id.clone();
    cfg.url = Some("http://localhost:8925".into());
    cfg.url_auto = true;
    engine.update_project(cfg).await.unwrap();

    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), config_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.url.as_deref(), Some("http://localhost:8926"));
    let snapshot = engine
        .list()
        .into_iter()
        .find(|s| s.config.id == id)
        .unwrap();
    assert_eq!(
        snapshot.config.url.as_deref(),
        Some("http://localhost:8926")
    );
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
}

/// Silent listener: a real TCP listener (kernel-assigned port 0), stdout
/// prints only a PORT= line and no log-recognizable URL — built to exercise
/// the port-probe fallback specifically.
fn silent_listener_cfg() -> ProjectConfig {
    ProjectConfig {
        id: new_id(),
        name: "silent-t".into(),
        note: None,
        path: "/tmp".into(),
        command: "perl -e '$| = 1; use IO::Socket::INET; my $s = IO::Socket::INET->new(LocalPort=>0, Listen=>1, Reuse=>1) or die $!; print \"PORT=\", $s->sockport, \"\\n\"; sleep 30;'"
            .into(),
        env: Default::default(),
        url: None,
        url_auto: false,
            no_ui: false,
        restart: RestartPolicy::Never,
        tags: Vec::new(),
        stacks: Vec::new(),
    }
}

#[tokio::test]
async fn silent_listener_gets_url_via_port_probe() {
    let engine = Arc::new(Engine::new(None));
    let mut config_rx = engine.subscribe_config_events();
    let id = engine.add_project(silent_listener_cfg()).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    // Read the kernel-assigned port from the logs
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let port = loop {
        let found = engine
            .tail_logs(&id, 50)
            .unwrap()
            .into_iter()
            .find_map(|l| {
                l.text
                    .strip_prefix("PORT=")
                    .and_then(|p| p.trim().parse::<u16>().ok())
            });
        if let Some(p) = found {
            break p;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "listening port not observed within the deadline"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    // The probe fallback (3s after Running) must backfill the URL as auto-detected
    let event = tokio::time::timeout(Duration::from_secs(8), config_rx.recv())
        .await
        .expect("port probe did not backfill the access URL")
        .unwrap();
    assert_eq!(event.project_id, id);
    assert_eq!(
        event.url.as_deref(),
        Some(format!("http://localhost:{port}").as_str())
    );
    let snapshot = engine
        .list()
        .into_iter()
        .find(|s| s.config.id == id)
        .unwrap();
    assert!(snapshot.config.url_auto);
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
}

/// An HTTPS log URL must be preserved; a new session without a URL log
/// line may probe the port again.
#[tokio::test]
async fn port_probe_preserves_log_url_and_resets_on_restart() {
    let engine = Engine::default();
    let mut config = silent_listener_cfg();
    config.command = "/usr/bin/perl -e '$|=1; use IO::Socket::INET; my $s=IO::Socket::INET->new(LocalPort=>0, Listen=>1, Reuse=>1) or die $!; print \"Local: https://localhost:\", $s->sockport, \"\\n\"; sleep 30;'".into();
    let id = engine.add_project(config).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while engine.list()[0].config.url.is_none() {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let url = engine.list()[0].config.url.clone().unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let probed_url = engine.list()[0].config.url.clone();
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    assert!(url.starts_with("https://localhost:"));
    assert_eq!(probed_url.as_deref(), Some(url.as_str()));

    let mut config = engine.list()[0].config.clone();
    config.command = silent_listener_cfg().command;
    engine.update_project(config).await.unwrap();
    let mut rx = engine.subscribe_config_events();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(8), rx.recv()).await;
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    assert!(
        event
            .unwrap()
            .unwrap()
            .url
            .unwrap()
            .starts_with("http://localhost:")
    );
}

/// No UI (headless service): neither learns from URL-bearing logs nor
/// backfills via port probe — the entire "Open" semantics is absent.
#[tokio::test(flavor = "multi_thread")]
async fn no_ui_disables_url_learning_and_port_probe() {
    let store = std::env::temp_dir().join(format!("noterm-test-{}.json", new_id()));
    let engine = Arc::new(Engine::load(store.clone()));

    // Log-learning leg: the same URL-logging service must keep url=None under no_ui
    let mut cfg = url_server_cfg(8931);
    cfg.no_ui = true;
    let id = engine.add_project(cfg).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        engine.list()[0].config.url.is_none(),
        "a no_ui service must not learn an access URL from logs"
    );
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();

    // Port-probe leg: silent listener + no_ui → no backfill
    let mut silent = silent_listener_cfg();
    silent.no_ui = true;
    let id2 = engine.add_project(silent).await.unwrap();
    engine.start(&id2, noterm_engine::Actor::Gui).await.unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(
        engine
            .list()
            .iter()
            .find(|s| s.config.id == id2)
            .unwrap()
            .config
            .url
            .is_none(),
        "a no_ui service must not get an access URL via port probe"
    );
    engine.stop(&id2, noterm_engine::Actor::Gui).await.unwrap();
    let _ = std::fs::remove_file(store);
}
