//! Engine lifecycle integration tests.
//!
//! Covers the Phase-1 acceptance edge cases:
//! - graceful quit: the SIGTERM path
//! - escalation to a SIGKILL backstop when SIGTERM is ignored
//! - whole-process-group kill with no orphans left behind
//! - unexpected exits classified Error, clean exits classified Stopped
//! - ring-buffer log replay
//! - config persistence roundtrip + auto-stop when deleting a running project

use std::time::{Duration, Instant};

use noterm_engine::{Engine, ProjectConfig, RestartPolicy, ServiceStatus, new_id};

fn cfg(command: &str) -> ProjectConfig {
    ProjectConfig {
        id: new_id(),
        name: format!("t-{}", &new_id()[..6]),
        note: None,
        path: "/tmp".into(),
        command: command.into(),
        env: Default::default(),
        url: None,
        url_auto: false,
        no_ui: false,
        restart: RestartPolicy::Never,
        tags: Vec::new(),
        stacks: Vec::new(),
    }
}

/// Whether any process-group member is still alive (ESRCH ⇒ all dead)
fn group_alive(pgid: u32) -> bool {
    // SAFETY: signal 0 only probes
    unsafe { libc::killpg(pgid as libc::pid_t, 0) == 0 }
}

/// Poll state until the condition holds, within a deadline
async fn wait_status(
    engine: &Engine,
    id: &str,
    timeout: Duration,
    pred: impl Fn(&ServiceStatus) -> bool,
) -> ServiceStatus {
    let deadline = Instant::now() + timeout;
    loop {
        let st = engine.state_of(id).unwrap();
        if pred(&st.status) {
            return st.status;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for state, now {:?} (id {id})", st.status);
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn normal_exit_is_stopped_with_code_zero() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("/bin/echo hello")).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = engine.state_of(&id).unwrap();
        if st.status == ServiceStatus::Stopped {
            assert_eq!(st.exit_code, Some(0));
            assert!(st.pid.is_none(), "pid must be cleared after exit");
            break;
        }
        // echo's waiter is attached inside start; only Starting→Running→Stopped can occur here
        assert_ne!(
            st.status,
            ServiceStatus::Error,
            "no error expected: {:?}",
            st
        );
        assert!(
            Instant::now() < deadline,
            "clean exit not observed within the deadline"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // No further stop after a clean exit (idempotent semantics: a clear NotRunning)
    assert!(matches!(
        engine.stop(&id, noterm_engine::Actor::Gui).await,
        Err(noterm_engine::EngineError::NotRunning)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn unexpected_exit_is_error_with_exit_code() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("exit 7")).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    wait_status(&engine, &id, Duration::from_secs(5), |s| {
        matches!(s, ServiceStatus::Error)
    })
    .await;
    let st = engine.state_of(&id).unwrap();
    assert_eq!(st.exit_code, Some(7));
    assert!(st.message.as_deref().unwrap_or_default().contains('7'));
}

/// A non-daemon command (sleep) dies the moment it receives TERM on stop — the main graceful-quit path
#[tokio::test(flavor = "multi_thread")]
async fn graceful_stop_uses_sigterm_and_cleans_group() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;

    let pgid = engine
        .state_of(&id)
        .unwrap()
        .pid
        .expect("running must carry a pid");

    let t0 = Instant::now();
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap(); // the default grace works too; covered separately for speed
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "the TERM main path must finish far faster than the timeout backstop"
    );

    assert!(
        !group_alive(pgid),
        "process group still has live members (orphans! pgid={pgid})"
    );
}

/// A service that ignores SIGTERM must be taken down by the SIGKILL backstop.
///
/// The victim is a single-process perl that installs SIG_IGN at startup,
/// avoiding the slow-interpreter-startup race window.
#[tokio::test(flavor = "multi_thread")]
async fn sigkill_fallback_when_sigterm_ignored() {
    let engine = Engine::default();
    let id = engine
        .add_project(cfg(
            "/usr/bin/perl -e '$SIG{TERM} = \"IGNORE\"; $| = 1; print \"ready\\n\"; sleep 30;'",
        ))
        .await
        .unwrap();
    engine.set_stop_grace(Duration::from_millis(600));
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    // Wait for Running and give perl time to finish its own init
    wait_status(&engine, &id, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;

    let pgid = engine.state_of(&id).unwrap().pid.unwrap();
    assert!(group_alive(pgid));

    let t0 = Instant::now();
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    let elapsed = t0.elapsed();

    // The escalation necessarily lands after grace, and the whole thing must not drag much past the outer 5s final-state ceiling
    assert!(
        elapsed >= Duration::from_millis(550),
        "returned too early — the grace period was skipped: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "should settle promptly after the KILL backstop: {elapsed:?}"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while group_alive(pgid) {
        assert!(
            Instant::now() < deadline,
            "process group still alive after SIGKILL (pgid={pgid})"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(engine.state_of(&id).unwrap().status, ServiceStatus::Stopped);
}

/// A shell spawning several background children: stop must wipe the whole group, no orphans
#[tokio::test(flavor = "multi_thread")]
async fn process_group_kill_leaves_no_orphans() {
    let engine = Engine::default();
    let id = engine
        .add_project(cfg("/bin/sleep 61 & /bin/sleep 62 & /bin/sleep 63 & wait"))
        .await
        .unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;

    let pgid = engine.state_of(&id).unwrap().pid.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await; // let the children actually come up

    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();

    // The process group's lifetime = that of its longest-lived member;
    // group gone ⇔ every member (all three sleeps) dead ⇒ no orphans
    let deadline = Instant::now() + Duration::from_secs(3);
    while group_alive(pgid) {
        assert!(
            Instant::now() < deadline,
            "processes still alive in the group (orphans, pgid={pgid})"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tail_logs_replays_recent_output() {
    let engine = Engine::default();
    let id = engine
        .add_project(cfg("/bin/echo alpha; /bin/echo beta"))
        .await
        .unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(5), |s| {
        matches!(s, ServiceStatus::Stopped)
    })
    .await;

    let lines = engine.tail_logs(&id, 10).unwrap();
    let joined = lines
        .iter()
        .map(|l| l.text.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(joined.contains("alpha"), "stdout replay missing: {joined}");
    assert!(joined.contains("beta"));
    assert!(
        joined.contains("$ "),
        "the start command itself must be recorded"
    );
}

/// Event-order smoke test: Starting(pid=None) → Running(pid=Some), both visible synchronously from start
#[tokio::test(flavor = "multi_thread")]
async fn event_flow_probe() {
    let engine = Engine::default();
    let mut ev_rx = engine.subscribe_events();
    let id = engine.add_project(cfg("/bin/sleep 30")).await.unwrap();

    let st = engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    assert_eq!(st.status, ServiceStatus::Running);
    assert!(st.pid.is_some());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(engine.state_of(&id).unwrap().status, ServiceStatus::Running);

    let events: Vec<_> = std::iter::from_fn(|| ev_rx.try_recv().ok()).collect();
    let seqs: Vec<u64> = events.iter().map(|e| e.state.seq).collect();
    assert_eq!(
        seqs,
        vec![1, 2],
        "events must be ordered Starting→Running: {events:?}"
    );
    assert_eq!(
        events.iter().map(|e| e.state.status).collect::<Vec<_>>(),
        vec![ServiceStatus::Starting, ServiceStatus::Running]
    );

    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_after_error_is_allowed() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("exit 1")).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(5), |s| {
        matches!(s, ServiceStatus::Error)
    })
    .await;

    // The Error state allows another start (the usual move after fixing config or a transient fault)
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let st = wait_status(&engine, &id, Duration::from_secs(3), |s| {
        matches!(s, ServiceStatus::Running | ServiceStatus::Error)
    })
    .await;
    // exit 1 fails again immediately; either resulting state is fine — the point is start was not rejected
    assert!(matches!(st, ServiceStatus::Running | ServiceStatus::Error));
}

/// Regression: the frontend create form carries no id (the engine generates one); deserialization must not fail with missing field `id`
#[test]
fn config_without_id_deserializes() {
    let json = r#"{
        "name": "remotion",
        "path": "/Users/x/remotion-fix",
        "command": "npm run dev",
        "env": {}
    }"#;
    let cfg: ProjectConfig = serde_json::from_str(json).expect("must deserialize without an id");
    assert_eq!(cfg.id, "");
    assert_eq!(cfg.name, "remotion");
}

#[tokio::test(flavor = "multi_thread")]
async fn add_project_without_id_generates_one() {
    let engine = Engine::default();
    let mut c = cfg("exit 1");
    c.id.clear(); // simulate the frontend form: empty id
    let id = engine.add_project(c).await.unwrap();
    assert!(!id.is_empty(), "the engine must generate an id");
    assert_eq!(engine.list().len(), 1);
}

/// Crash auto-restart: under OnFailure an unexpected crash is repeatedly revived; after the consecutive-crash budget is exhausted it gives up with a readable note
#[tokio::test(flavor = "multi_thread")]
async fn on_failure_policy_restarts_until_budget_exhausted() {
    let engine = Engine::default();
    engine.set_restart_delay(10);
    let mut c = cfg("exit 1");
    c.restart = RestartPolicy::OnFailure;
    let id = engine.add_project(c).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let st = engine.state_of(&id).unwrap();
        if matches!(
            st.fail_reason,
            Some(noterm_engine::types::FailReason::CrashLoop { .. })
        ) {
            assert_eq!(st.status, ServiceStatus::Error);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "consecutive-crash budget not exhausted within the deadline: {:?}",
            st
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// OnFailure does not rescue clean exits: the script finishes and stays stopped
#[tokio::test(flavor = "multi_thread")]
async fn on_failure_policy_leaves_clean_exit_alone() {
    let engine = Engine::default();
    engine.set_restart_delay(10);
    let mut c = cfg("/bin/echo done");
    c.restart = RestartPolicy::OnFailure;
    let id = engine.add_project(c).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(5), |s| {
        *s == ServiceStatus::Stopped
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        engine.state_of(&id).unwrap().status,
        ServiceStatus::Stopped,
        "a clean exit must not be auto-restarted"
    );
}

/// The Always policy revives even clean exits; repeated instant exits likewise exhaust the budget and give up (final state Stopped)
#[tokio::test(flavor = "multi_thread")]
async fn always_policy_restarts_clean_exit_but_gives_up_on_loop() {
    let engine = Engine::default();
    engine.set_restart_delay(10);
    let mut c = cfg("/usr/bin/true"); // macOS keeps true in /usr/bin, not /bin
    c.restart = RestartPolicy::Always;
    let id = engine.add_project(c).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let st = engine.state_of(&id).unwrap();
        if st.fail_reason == Some(noterm_engine::types::FailReason::RepeatedExit) {
            assert_eq!(st.status, ServiceStatus::Stopped);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the Always policy did not settle within the deadline: {:?}",
            st
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// An explicit stop never triggers auto-restart (even with the policy on)
#[tokio::test(flavor = "multi_thread")]
async fn manual_stop_never_triggers_auto_restart() {
    let engine = Engine::default();
    engine.set_restart_delay(10);
    let mut c = cfg("/bin/sleep 60");
    c.restart = RestartPolicy::OnFailure;
    let id = engine.add_project(c).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        engine.state_of(&id).unwrap().status,
        ServiceStatus::Stopped,
        "no auto-restart after a manual stop"
    );
}

/// Exit cleanup: stop_all stops every running service concurrently and silently skips the rest
#[tokio::test(flavor = "multi_thread")]
async fn stop_all_stops_every_running_service() {
    let engine = Engine::default();
    let a = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    let b = engine.add_project(cfg("/bin/sleep 61")).await.unwrap();
    let c = engine.add_project(cfg("/bin/echo done")).await.unwrap();
    engine.start(&a, noterm_engine::Actor::Gui).await.unwrap();
    engine.start(&b, noterm_engine::Actor::Gui).await.unwrap();
    engine.start(&c, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &c, Duration::from_secs(5), |s| {
        *s == ServiceStatus::Stopped
    })
    .await;

    engine.stop_all().await;

    for id in [a, b, c] {
        assert_eq!(
            engine.state_of(&id).unwrap().status,
            ServiceStatus::Stopped,
            "project {id} should be stopped after stop_all"
        );
    }
    // Repeated calls on an empty engine must be safe and idempotent
    engine.stop_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn persistence_roundtrip_and_remove_running() {
    let dir = std::env::temp_dir().join(format!("noterm-test-{}", new_id()));
    let path = dir.join("projects.json");

    let engine = Engine::new(Some(path.clone()));
    let a = engine.add_project(cfg("/bin/echo a")).await.unwrap();
    let b = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    drop(engine);

    let reloaded = Engine::load(path.clone());
    let list = reloaded.list();
    assert_eq!(list.len(), 2, "unexpected number of restored projects");
    assert_eq!(list[0].config.id, a);
    assert_eq!(list[1].config.id, b);
    assert!(
        reloaded
            .list()
            .iter()
            .all(|s| s.state.status == ServiceStatus::Stopped)
    );

    // Deleting a running project: stop first, then delete — nothing left running
    reloaded.start(&b, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&reloaded, &b, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;
    reloaded.remove_project(&b).await.unwrap();
    assert!(
        reloaded.state_of(&b).is_err(),
        "a deleted project must be gone from the registry"
    );
    assert_eq!(
        reloaded.list().len(),
        1,
        "only project a should remain in the list"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn add_project_detects_stacks_from_path() {
    let dir = std::env::temp_dir().join(format!("noterm-stacks-e2e-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
    std::fs::write(dir.join(".nvmrc"), "v22.14.0\n").unwrap();
    std::fs::write(dir.join("Dockerfile"), "FROM node:22\n").unwrap();

    let engine = Engine::new(None);
    let config = ProjectConfig {
        path: dir.to_string_lossy().into_owned(),
        ..cfg("npm run dev")
    };
    let id = engine.add_project(config).await.unwrap();
    let snapshot = engine
        .list()
        .into_iter()
        .find(|s| s.config.id == id)
        .unwrap();
    let stacks = &snapshot.config.stacks;
    assert_eq!(stacks.len(), 2, "Node.js and Docker should be identified");
    assert_eq!(stacks[0].name, "Node.js");
    assert_eq!(stacks[0].version.as_deref(), Some("22.14.0"));
    assert_eq!(stacks[1].name, "Docker");

    // After updating to a manifest-less directory, probing should come back empty
    let mut updated = snapshot.config.clone();
    updated.path = "/tmp".into();
    engine.update_project(updated).await.unwrap();
    assert!(engine.list().iter().all(|s| s.config.stacks.is_empty()));

    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn load_refreshes_stacks_for_legacy_store() {
    let dir = std::env::temp_dir().join(format!("noterm-stacks-legacy-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"").unwrap();

    // Legacy persistence file: projects carry no stacks field
    let store_path = dir.join("projects.json");
    let legacy = serde_json::json!({
        "version": 1,
        "projects": [{
            "id": "legacy-1",
            "name": "legacy",
            "path": dir.to_string_lossy(),
            "command": "cargo run"
        }]
    });
    std::fs::write(&store_path, legacy.to_string()).unwrap();

    let engine = Engine::load(store_path);
    let snapshot = engine
        .list()
        .into_iter()
        .find(|s| s.config.id == "legacy-1")
        .expect("the project should be restored");
    assert_eq!(
        snapshot.config.stacks,
        vec![noterm_engine::StackInfo::new("Rust")],
        "legacy archives should get stacks backfilled at load time"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// Regression: lines containing invalid UTF-8 no longer kill the log pipe.
/// printf emits 0xFF 0xFE (illegal UTF-8) followed by a normal line; both
/// must be recorded. Before the fix, lines() bailed with InvalidData on the
/// first line and every subsequent log was lost.
#[tokio::test(flavor = "multi_thread")]
async fn invalid_utf8_output_does_not_kill_log_pipe() {
    let engine = Engine::default();
    let id = engine
        .add_project(cfg(
            "/usr/bin/printf 'bad:\\377\\376 line\\nthen good line\\n'; /bin/sleep 0.3",
        ))
        .await
        .unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(5), |s| {
        matches!(s, ServiceStatus::Stopped)
    })
    .await;

    let lines = engine.tail_logs(&id, 10).unwrap();
    let joined = lines
        .iter()
        .map(|l| l.text.clone())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        joined.contains("then good line"),
        "the good line after invalid UTF-8 must survive (pipe not dead): {joined}"
    );
    assert!(
        joined.contains("bad:"),
        "the illegal-byte line should keep its readable prefix via lossy conversion: {joined}"
    );
}

/// Regression: when the process exits on its own exactly between stop's
/// decision and the pgid lookup, stop returns Ok with a final state instead
/// of panicking on expect. A short-lived process plus an immediate stop
/// creates the race window at high frequency; looping raises the hit rate.
#[tokio::test(flavor = "multi_thread")]
async fn stop_race_with_self_exit_returns_ok_not_panic() {
    for _ in 0..8 {
        let engine = Engine::default();
        let id = engine.add_project(cfg("/bin/sleep 0.05")).await.unwrap();
        let _ = engine.start(&id, noterm_engine::Actor::Gui).await;
        // Don't wait for a state: request the stop immediately, racing the natural exit
        let res = engine.stop(&id, noterm_engine::Actor::Gui).await;
        match res {
            Ok(st) => {
                assert!(
                    matches!(st.status, ServiceStatus::Stopped | ServiceStatus::Running),
                    "a successful stop must return a final or in-flight state: {:?}",
                    st.status
                );
                if st.status == ServiceStatus::Running {
                    // The waiter hasn't landed yet (in the grace wait); let it settle
                    let final_st = wait_status(&engine, &id, Duration::from_secs(5), |s| {
                        !matches!(s, ServiceStatus::Running | ServiceStatus::Starting)
                    })
                    .await;
                    assert_eq!(final_st, ServiceStatus::Stopped);
                }
            }
            Err(e) => {
                // NotRunning (the process exited first) is also a legal race outcome
                assert!(
                    matches!(e, noterm_engine::EngineError::NotRunning),
                    "unexpected error: {e:?}"
                );
            }
        }
    }
}

/// Regression: start/stop for different projects hold their own op locks
/// and can reach persist concurrently; interleaved tmp writes + renames
/// could once commit a truncated half-archive (falling back to .bak on the
/// next launch = losing every project config). With persist mutexed, an
/// archive read at any moment must be complete JSON.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_lifecycle_keeps_store_valid() {
    let dir = std::env::temp_dir().join(format!("noterm-persist-race-{}", new_id()));
    let path = dir.join("projects.json");
    let engine = std::sync::Arc::new(Engine::new(Some(path.clone())));

    let a = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    let b = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();

    for _ in 0..6 {
        // The two projects' starts run concurrently (independent op locks → concurrent persist)
        let (ea, eb) = (
            std::sync::Arc::clone(&engine),
            std::sync::Arc::clone(&engine),
        );
        let (ia, ib) = (a.clone(), b.clone());
        let sa = tokio::spawn(async move {
            let _ = ea.start(&ia, noterm_engine::Actor::Gui).await;
        });
        let sb = tokio::spawn(async move {
            let _ = eb.start(&ib, noterm_engine::Actor::Gui).await;
        });
        let _ = sa.await;
        let _ = sb.await;

        // Interleave another round of stops with the other's starts to raise persist frequency
        let (ea, eb) = (
            std::sync::Arc::clone(&engine),
            std::sync::Arc::clone(&engine),
        );
        let (ia, ib) = (a.clone(), b.clone());
        let sc = tokio::spawn(async move {
            let _ = ea.stop(&ia, noterm_engine::Actor::Gui).await;
        });
        let sd = tokio::spawn(async move {
            let _ = eb.start(&ib, noterm_engine::Actor::Gui).await;
        });
        let _ = sc.await;
        let _ = sd.await;
        let (ea, eb) = (
            std::sync::Arc::clone(&engine),
            std::sync::Arc::clone(&engine),
        );
        let (ia, ib) = (a.clone(), b.clone());
        let se = tokio::spawn(async move {
            let _ = ea.stop(&ia, noterm_engine::Actor::Gui).await;
        });
        let sf = tokio::spawn(async move {
            let _ = eb.stop(&ib, noterm_engine::Actor::Gui).await;
        });
        let _ = se.await;
        let _ = sf.await;

        let json = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str::<noterm_engine::PersistedStore>(&json)
            .expect("the archive must be complete JSON (persist mutex broken)");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// Caller-supplied id collision → IdExists (HTTP 409), not NotFound/404
#[tokio::test(flavor = "multi_thread")]
async fn duplicate_custom_id_conflicts() {
    let engine = Engine::default();
    let mut c = cfg("true");
    c.id = "dup-1".into();
    engine.add_project(c.clone()).await.unwrap();
    let err = engine.add_project(c).await.unwrap_err();
    assert!(
        matches!(err, noterm_engine::EngineError::IdExists(_)),
        "an id collision must yield IdExists: {err:?}"
    );
}

/// The id is embedded in log filenames and URL path segments; illegal forms (path escapes/separators) are rejected outright
#[tokio::test(flavor = "multi_thread")]
async fn invalid_custom_id_rejected() {
    let engine = Engine::default();
    for bad in ["../evil", "a/b", "a b", "id?x"] {
        let mut c = cfg("true");
        c.id = bad.into();
        assert!(
            engine.add_project(c).await.is_err(),
            "illegal ids must be rejected: {bad}"
        );
    }
    assert_eq!(engine.list().len(), 0);
    // Legal forms pass as usual (engine-generated ids are 16-hex)
    let mut c = cfg("true");
    c.id = "demo-http_1".into();
    assert_eq!(engine.add_project(c).await.unwrap(), "demo-http_1");
}

/// update rejects empty names with the same policy as add (the HTTP API is first-class, not just the frontend form)
#[tokio::test(flavor = "multi_thread")]
async fn update_rejects_empty_name() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("true")).await.unwrap();
    let mut c = cfg("true");
    c.id = id.clone();
    c.name = "   ".into();
    let err = engine.update_project(c).await.unwrap_err();
    assert!(
        err.to_string().contains("project name must not be empty"),
        "an empty-name update must be rejected: {err:?}"
    );
}

/// Log lines carry an engine-level monotonic seq (the frontend dedupes startup backfill against the live stream by it)
#[tokio::test(flavor = "multi_thread")]
async fn log_lines_carry_monotonic_seq() {
    let engine = Engine::default();
    let id = engine
        .add_project(cfg("/bin/echo one; /bin/echo two"))
        .await
        .unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(5), |s| {
        matches!(s, ServiceStatus::Stopped)
    })
    .await;

    let lines = engine.tail_logs(&id, 10).unwrap();
    let seqs: Vec<u64> = lines.iter().map(|l| l.seq).collect();
    assert!(seqs.iter().all(|s| *s > 0), "seq must start at 1: {seqs:?}");
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    assert_eq!(
        seqs, sorted,
        "seq must be strictly increasing in replay order: {seqs:?}"
    );
}

/// halt_all is the exit-path signal-level fast stop — no waiting for final states, yet groups must still be wiped out shortly
#[tokio::test(flavor = "multi_thread")]
async fn halt_all_kills_running_groups_quickly() {
    let engine = Engine::default();
    let a = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    let b = engine.add_project(cfg("/bin/sleep 61")).await.unwrap();
    engine.start(&a, noterm_engine::Actor::Gui).await.unwrap();
    let pgid_a = engine
        .state_of(&a)
        .unwrap()
        .pid
        .expect("running carries a pid");
    let pgid_b = engine
        .start(&b, noterm_engine::Actor::Gui)
        .await
        .unwrap()
        .pid
        .expect("start returns the Running state");

    let t0 = Instant::now();
    engine.halt_all().await;
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "halt_all must not be held up by final-state confirmation: {:?}",
        t0.elapsed()
    );

    for pgid in [pgid_a, pgid_b] {
        let deadline = Instant::now() + Duration::from_secs(3);
        while group_alive(pgid) {
            assert!(
                Instant::now() < deadline,
                "process group still alive after halt (pgid={pgid})"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
}

/// The leader honors TERM while a child ignores it: stop must wait for the whole group to exit.
#[tokio::test(flavor = "multi_thread")]
async fn stop_waits_for_term_ignoring_descendant() {
    let engine = Engine::default();
    engine.set_stop_grace(Duration::from_millis(150));
    let id = engine.add_project(cfg(
        "/usr/bin/perl -e '$|=1; if (fork()==0) { $SIG{TERM}=\"IGNORE\"; print \"child-ready\\n\"; sleep 20; exit; } sleep 20;'",
    )).await.unwrap();
    let pgid = engine
        .start(&id, noterm_engine::Actor::Gui)
        .await
        .unwrap()
        .pid
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !engine
        .tail_logs(&id, 20)
        .unwrap()
        .iter()
        .any(|l| l.text == "child-ready")
    {
        assert!(Instant::now() < deadline, "child not ready yet");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let result = engine.stop(&id, noterm_engine::Actor::Gui).await;
    let alive = group_alive(pgid);
    // Clean up this case's process group even when assertions fail.
    if alive {
        unsafe {
            libc::killpg(pgid as i32, libc::SIGKILL);
        }
    }
    assert_eq!(result.unwrap().status, ServiceStatus::Stopped);
    assert!(!alive, "children still alive after a successful stop");
}

async fn crashing_with_pending_restart(engine: &Engine) -> String {
    engine.set_restart_delay(1000);
    let mut config = cfg("exit 7");
    config.restart = RestartPolicy::OnFailure;
    let id = engine.add_project(config).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(engine, &id, Duration::from_secs(5), |s| {
        *s == ServiceStatus::Error
    })
    .await;
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_cancels_auto_restart_during_backoff() {
    let engine = Engine::default();
    let id = crashing_with_pending_restart(&engine).await;
    let seq = engine.state_of(&id).unwrap().seq;
    let _ = engine.stop(&id, noterm_engine::Actor::Gui).await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(
        engine.state_of(&id).unwrap().seq,
        seq,
        "the old task still restarts after stopping"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_session_supersedes_previous_restart_task() {
    let engine = Engine::default();
    let id = crashing_with_pending_restart(&engine).await;
    let mut config = engine.list()[0].config.clone();
    config.command = "/bin/sleep 20".into();
    engine.update_project(config).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    let seq = engine.state_of(&id).unwrap().seq;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let state = engine.state_of(&id).unwrap();
    engine.remove_project(&id).await.unwrap();
    assert_eq!(state.status, ServiceStatus::Stopped);
    assert_eq!(
        state.seq, seq,
        "the old task was started anew after a manual start and stop"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_all_cancels_pending_auto_restart() {
    let engine = Engine::default();
    let id = crashing_with_pending_restart(&engine).await;
    engine.stop_all().await;
    let seq = engine.state_of(&id).unwrap().seq;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert_eq!(engine.state_of(&id).unwrap().seq, seq);
}
