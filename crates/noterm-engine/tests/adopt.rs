//! Integration tests for surviving-process adoption.
//!
//! Covers: adopting still-live process groups after an app restart (identity
//! = live pgid + matching working directory); stale hint cleanup; a cwd
//! mismatch is not adopted; legacy stores (no runtime section) load with
//! zero migration.

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use noterm_engine::{Engine, ProjectConfig, RestartPolicy, ServiceStatus, new_id};

fn cfg(id: &str) -> ProjectConfig {
    ProjectConfig {
        id: id.into(),
        name: id.into(),
        note: None,
        path: "/tmp".into(),
        command: "sleep 60".into(),
        env: Default::default(),
        url: None,
        url_auto: false,
        no_ui: false,
        restart: RestartPolicy::Never,
        tags: Vec::new(),
        stacks: Vec::new(),
    }
}

fn temp_store() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("noterm-adopt-{}.json", new_id()))
}

/// Whether the process group still has live members (ESRCH ⇒ all dead)
fn group_alive(pgid: u32) -> bool {
    // SAFETY: signal 0 only, no process is actually signalled
    unsafe { libc::killpg(pgid as libc::pid_t, 0) == 0 }
}

/// Poll state until the predicate holds, within a deadline
async fn wait_status(
    engine: &Engine,
    id: &str,
    secs: u64,
    pred: impl Fn(&ServiceStatus) -> bool,
) -> ServiceStatus {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        let st = engine.state_of(id).unwrap();
        if pred(&st.status) {
            return st.status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for state; current {:?}",
            st.status
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
}

/// Spawn a sleep with its own process group; returns (pid, pgid) for group kills
fn spawn_own_group(seconds: u32) -> std::io::Result<(u32, u32)> {
    spawn_own_group_seconds_in(seconds, "/tmp")
}

fn spawn_own_group_seconds_in(seconds: u32, cwd: &str) -> std::io::Result<(u32, u32)> {
    let child = Command::new("sleep")
        .arg(seconds.to_string())
        .process_group(0)
        .current_dir(cwd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let pid = child.id();
    let pgid = unsafe { libc::getpgid(pid as libc::pid_t) as u32 };
    Ok((pid, pgid))
}

#[tokio::test(flavor = "multi_thread")]
async fn adopts_surviving_process_after_engine_restart() {
    let store = temp_store();
    let engine_a = Engine::load(store.clone());
    engine_a.add_project(cfg("c-sleep")).await.unwrap();
    engine_a
        .start("c-sleep", noterm_engine::Actor::Gui)
        .await
        .unwrap();
    assert_eq!(
        engine_a.state_of("c-sleep").unwrap().status,
        ServiceStatus::Running
    );

    // start has already persisted the adoption hint
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(
        json.contains("runtime"),
        "the store should contain the runtime hint section"
    );

    // Simulate an app restart: a fresh engine loads the same store and adopts the surviving process automatically
    let engine_b = Engine::load(store.clone());
    let st = engine_b.state_of("c-sleep").unwrap();
    assert_eq!(
        st.status,
        ServiceStatus::Running,
        "should show running after the restart"
    );
    assert!(
        st.pid.is_some(),
        "adoption should hold the process group pid"
    );
    assert!(
        st.started_at_ms.is_some(),
        "adoption should preserve the original start time"
    );

    // The adopted process can be stopped normally (there is no waiter; stop_service emits the terminal state on its behalf)
    engine_b
        .stop("c-sleep", noterm_engine::Actor::Gui)
        .await
        .unwrap();
    assert_eq!(
        engine_b.state_of("c-sleep").unwrap().status,
        ServiceStatus::Stopped
    );

    // The process group is really gone and the hint is cleared
    let pgid = st.pid.unwrap();
    let rc = unsafe { libc::killpg(pgid as libc::pid_t, 0) };
    assert_ne!(rc, 0, "the process group should be gone after stop");
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(
        !json.contains("runtime"),
        "the hint should be cleared from the store after stop"
    );
    let _ = std::fs::remove_file(&store);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_hint_with_dead_group_is_cleaned_without_adopting() {
    let store = temp_store();
    // Create a definitely-dead process group: start it with its own group, then kill the whole group
    let (_pid, pgid) = spawn_own_group(60).unwrap();
    unsafe { libc::killpg(pgid as libc::pid_t, libc::SIGKILL) };
    std::thread::sleep(std::time::Duration::from_millis(50));

    let content = format!(
        r#"{{"version":1,"projects":[{{"id":"c-gone","name":"c-gone","path":"/tmp","command":"sleep 60","env":{{}},"restart":"never","tags":[],"stacks":[]}}],"runtime":{{"c-gone":{{"pgid":{pgid},"started_at_ms":1234567890}}}}}}"#
    );
    std::fs::write(&store, content).unwrap();

    let engine = Engine::load(store.clone());
    assert_eq!(
        engine.state_of("c-gone").unwrap().status,
        ServiceStatus::Stopped,
        "a dead group must not be adopted"
    );
    // The stale hint was already cleaned up and persisted during load
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(
        !json.contains("runtime"),
        "a stale hint should be cleared from the store"
    );
    let _ = std::fs::remove_file(&store);
}

#[tokio::test(flavor = "multi_thread")]
async fn cwd_mismatch_is_not_adopted() {
    let store = temp_store();
    // Use the test process's own group as a "live but foreign" group: no member has the cwd below
    let pgid = unsafe { libc::getpgid(0) } as u32;
    let content = format!(
        r#"{{"version":1,"projects":[{{"id":"c-other","name":"c-other","path":"/nonexistent-noterm-test","command":"sleep 60","env":{{}},"restart":"never","tags":[],"stacks":[]}}],"runtime":{{"c-other":{{"pgid":{pgid},"started_at_ms":1234567890}}}}}}"#
    );
    std::fs::write(&store, content).unwrap();

    let engine = Engine::load(store.clone());
    assert_eq!(
        engine.state_of("c-other").unwrap().status,
        ServiceStatus::Stopped,
        "a live process group with a non-matching cwd must not be adopted"
    );
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(
        !json.contains("runtime"),
        "a non-matching hint should be discarded and cleared"
    );
    let _ = std::fs::remove_file(&store);
}

#[test]
fn legacy_store_without_runtime_loads() {
    let store = temp_store();
    std::fs::write(
        &store,
        r#"{"version":1,"projects":[{"id":"c-old","name":"c-old","path":"/tmp","command":"sleep 60","env":{},"restart":"never","tags":[],"stacks":[]}]}"#,
    )
    .unwrap();
    let engine = Engine::load(store.clone());
    assert_eq!(engine.list().len(), 1, "a legacy store should load fine");
    assert_eq!(
        engine.state_of("c-old").unwrap().status,
        ServiceStatus::Stopped
    );
    let _ = std::fs::remove_file(&store);
}

/// Regression: after the leader process exits unexpectedly, surviving
/// members of the same group (grandchildren) are cleaned up with SIGTERM.
/// `sleep 30 & /usr/bin/false`: the shell (leader) exits non-zero and the
/// `sleep 30` stays in the group.
#[tokio::test(flavor = "multi_thread")]
async fn leader_crash_sigterms_surviving_group_members() {
    let engine = Engine::default();
    let id = engine
        .add_project(ProjectConfig {
            command: "sleep 30 & /usr/bin/false".into(),
            ..cfg("c-orphan")
        })
        .await
        .unwrap();
    let st = engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let pgid = st.pid.expect("Running state carries the pgid");

    // After the shell exits (Error), the grandchild should die from the group cleanup signal
    wait_status(&engine, &id, 5, |s| matches!(s, ServiceStatus::Error)).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while group_alive(pgid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the orphaned grandchild was not cleaned up (pgid={pgid})"
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
}

/// Regression: an adopted process dying unexpectedly → lands in Error and
/// restarts per RestartPolicy (the new session is supervised by a waiter,
/// with a fresh pgid). Matches native crash semantics: behaviour stays
/// identical across a NoTerm restart.
///
/// #[ignore]: the dev sandbox blocks killpg against process groups created
/// by tests (even dead-group probes return EPERM, which signal_pg
/// conservatively treats as alive), so death cannot be simulated; it runs
/// in real environments (GUI/CI).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "sandbox blocks group signals, death cannot be simulated; runs in real environments (manual GUI/CI)"]
async fn adopted_crash_follows_restart_policy() {
    let store = temp_store();
    // Short-lived process (exits naturally after 0.5s): simulates an
    // "adopted process dying on its own" — the watchdog should land in
    // Error and restart per policy. No external killpg is used to induce the
    // crash: the dev sandbox may refuse to signal an independent process
    // group (EPERM), and signal_pg would conservatively treat it as alive
    // and hang the test
    let (_pid, pgid) = spawn_own_group_seconds_in(1, "/tmp").expect("spawn sleep");
    let content = format!(
        r#"{{"version":1,"projects":[{{"id":"c-adopted","name":"c-adopted","path":"/tmp","command":"sleep 60","env":{{}},"restart":"on_failure","tags":[],"stacks":[]}}],"runtime":{{"c-adopted":{{"pgid":{pgid},"started_at_ms":1234567890}}}}}}"#
    );
    std::fs::write(&store, content).unwrap();

    let engine = std::sync::Arc::new(Engine::load(store.clone()));
    assert_eq!(
        engine.state_of("c-adopted").unwrap().status,
        ServiceStatus::Running,
        "the surviving process should be adopted"
    );
    engine.set_restart_delay(100);

    let watcher = tokio::spawn({
        let e = std::sync::Arc::clone(&engine);
        async move { e.run_adopt_watch().await }
    });

    // The process exits naturally after ~1s; the watchdog (2s period) should detect it, land in Error, and restart per policy
    let mut seen: Vec<&'static str> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let status = engine.state_of("c-adopted").unwrap().status;
        let label = match status {
            ServiceStatus::Starting => "starting",
            ServiceStatus::Running => "running",
            ServiceStatus::Stopped => "stopped",
            ServiceStatus::Error => "error",
        };
        if seen.last() != Some(&label) {
            seen.push(label);
        }
        // The trace must show error first, then running again: the crash landed and the policy restart completed
        if seen.contains(&"error") && seen.last() == Some(&"running") && seen.len() >= 2 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "status trace: {seen:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let new_pgid = engine
        .state_of("c-adopted")
        .unwrap()
        .pid
        .expect("should hold the new pgid after the restart");
    assert_ne!(new_pgid, pgid, "a restart should produce a new session");

    watcher.abort();
    let _ = engine.stop("c-adopted", noterm_engine::Actor::Gui).await;
    let _ = std::fs::remove_file(&store);
}

/// Regression: when an adopted process ignores SIGTERM, stop must escalate
/// to the SIGKILL fallback, then poll to confirm the group is dead and emit
/// Stopped itself — before the fix a single probe misjudged it as "still
/// alive", fell into the branch that waits for a waiter (an adopted session
/// has no waiter), falsely reported a stop timeout after 5s, left the state
/// stuck in Running, and made the watchdog skip forever via stop_req.
#[tokio::test(flavor = "multi_thread")]
async fn adopted_sigkill_stop_confirms_terminal_state() {
    let store = temp_store();
    // Single-process perl that ignores TERM (the same victim process as sigkill_fallback in lifecycle)
    let mut c = cfg("c-hold");
    c.command =
        "/usr/bin/perl -e '$SIG{TERM} = \"IGNORE\"; $| = 1; print \"ready\\n\"; sleep 60;'".into();

    let engine_a = Engine::load(store.clone());
    engine_a.add_project(c).await.unwrap();
    engine_a
        .start("c-hold", noterm_engine::Actor::Gui)
        .await
        .unwrap();
    assert_eq!(
        engine_a.state_of("c-hold").unwrap().status,
        ServiceStatus::Running
    );
    // Give perl time to install SIG_IGN
    std::thread::sleep(std::time::Duration::from_millis(250));

    // Simulate an app restart: a fresh engine adopts the still-running perl
    let engine_b = Engine::load(store.clone());
    assert_eq!(
        engine_b.state_of("c-hold").unwrap().status,
        ServiceStatus::Running,
        "the surviving process should be adopted"
    );
    let pgid = engine_b.state_of("c-hold").unwrap().pid.unwrap();
    engine_b.set_stop_grace(std::time::Duration::from_millis(500));

    let t0 = std::time::Instant::now();
    engine_b
        .stop("c-hold", noterm_engine::Actor::Gui)
        .await
        .expect(
            "stopping an adopted process via SIGKILL must confirm success (not a false timeout)",
        );
    assert_eq!(
        engine_b.state_of("c-hold").unwrap().status,
        ServiceStatus::Stopped,
        "the state must reach Stopped after a successful stop"
    );
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(4),
        "KILL fallback + polled confirmation should be far faster than the old 5s false-timeout path: {:?}",
        t0.elapsed()
    );

    // The group is really dead
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while group_alive(pgid) {
        assert!(
            std::time::Instant::now() < deadline,
            "the adopted process group is still alive after SIGKILL (pgid={pgid})"
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let _ = std::fs::remove_file(&store);
}

/// Regression: a corrupt store is backed up as .bak and an empty engine is returned, rather than silently overwriting and losing the config.
#[test]
fn corrupt_store_is_backed_up_as_bak() {
    let store = temp_store();
    std::fs::write(&store, "{ not valid json !!!").unwrap();
    let engine = Engine::load(store.clone());
    assert_eq!(
        engine.list().len(),
        0,
        "a corrupt store should yield an empty engine"
    );
    assert!(
        std::fs::read_to_string(store.with_extension("json.bak")).is_ok(),
        "a corrupt store should be kept as .bak"
    );
    let _ = std::fs::remove_file(&store);
    let _ = std::fs::remove_file(store.with_extension("json.bak"));
}

#[tokio::test(flavor = "multi_thread")]
async fn adopted_pending_restart_respects_stop_and_recreated_id() {
    use noterm_engine::Actor;
    use std::sync::Arc;
    use std::time::Duration;

    for recreate in [false, true] {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("adopt-cancel-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("projects.json");
        let original = Engine::load(store.clone());
        let mut config = cfg("adopt-cancel");
        config.path = "/".into();
        original.add_project(config.clone()).await.unwrap();
        original.start(&config.id, Actor::Gui).await.unwrap();
        let adopted = Arc::new(Engine::load(store));
        assert_eq!(
            adopted.state_of(&config.id).unwrap().status,
            ServiceStatus::Running
        );
        config.restart = RestartPolicy::OnFailure;
        adopted.update_project(config.clone()).await.unwrap();
        adopted.set_restart_delay(1000);
        // The original host stops the real process; the adopter learns about the exit through its own watch task.
        original.stop(&config.id, Actor::Gui).await.unwrap();
        let watcher = tokio::spawn(Arc::clone(&adopted).run_adopt_watch());
        wait_status(&adopted, &config.id, 5, |s| *s == ServiceStatus::Error).await;
        if recreate {
            adopted.remove_project(&config.id).await.unwrap();
            adopted.add_project(config.clone()).await.unwrap();
        } else {
            let _ = adopted.stop(&config.id, Actor::Gui).await;
        }
        let before = adopted.state_of(&config.id).unwrap();
        tokio::time::sleep(Duration::from_millis(1300)).await;
        let after = adopted.state_of(&config.id).unwrap();
        watcher.abort();
        adopted.remove_project(&config.id).await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(after.status, before.status);
        assert_eq!(
            after.seq, before.seq,
            "a stale adoption task kept starting after the manual action"
        );
    }
}
