//! 幸存进程认领（adopt）集成测试。
//!
//! 覆盖：应用重启后接管仍存活的进程组（身份 = pgid 存活 + 工作目录吻合）；
//! 过期线索清理；目录不吻合不误认；旧格式存档（无 runtime 段）零迁移加载。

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

/// 进程组是否仍有存活成员（ESRCH ⇒ 全灭）
fn group_alive(pgid: u32) -> bool {
    // SAFETY: 仅探测信号 0
    unsafe { libc::killpg(pgid as libc::pid_t, 0) == 0 }
}

/// 截止时间内轮询状态直到满足条件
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
            "等待状态超时：当前 {:?}",
            st.status
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
}

/// 起一个自带进程组的 sleep，返回 (pid, pgid)；杀组用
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

    // start 已落盘认领线索
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(json.contains("runtime"), "存档应包含 runtime 线索段");

    // 模拟应用重启：新引擎加载同一存档，幸存进程应被自动接管
    let engine_b = Engine::load(store.clone());
    let st = engine_b.state_of("c-sleep").unwrap();
    assert_eq!(st.status, ServiceStatus::Running, "重启后应显示运行中");
    assert!(st.pid.is_some(), "接管后应持有进程组 pid");
    assert!(st.started_at_ms.is_some(), "接管应保留原启动时刻");

    // 接管后的进程可正常停止（无 waiter，由 stop_service 代发终态）
    engine_b
        .stop("c-sleep", noterm_engine::Actor::Gui)
        .await
        .unwrap();
    assert_eq!(
        engine_b.state_of("c-sleep").unwrap().status,
        ServiceStatus::Stopped
    );

    // 进程组确实消亡、线索已清
    let pgid = st.pid.unwrap();
    let rc = unsafe { libc::killpg(pgid as libc::pid_t, 0) };
    assert_ne!(rc, 0, "停止后进程组应已消亡");
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(!json.contains("runtime"), "停止后线索应从存档清除");
    let _ = std::fs::remove_file(&store);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_hint_with_dead_group_is_cleaned_without_adopting() {
    let store = temp_store();
    // 制造一个确定已消亡的进程组：自带组启动后整组杀掉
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
        "死组不应被接管"
    );
    // 过期线索在 load 内已被清理并落盘
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(!json.contains("runtime"), "过期线索应从存档清除");
    let _ = std::fs::remove_file(&store);
}

#[tokio::test(flavor = "multi_thread")]
async fn cwd_mismatch_is_not_adopted() {
    let store = temp_store();
    // 用测试进程自己的进程组当"存活但陌生"的组：组内没有成员的 cwd 是下面这个路径
    let pgid = unsafe { libc::getpgid(0) } as u32;
    let content = format!(
        r#"{{"version":1,"projects":[{{"id":"c-other","name":"c-other","path":"/nonexistent-noterm-test","command":"sleep 60","env":{{}},"restart":"never","tags":[],"stacks":[]}}],"runtime":{{"c-other":{{"pgid":{pgid},"started_at_ms":1234567890}}}}}}"#
    );
    std::fs::write(&store, content).unwrap();

    let engine = Engine::load(store.clone());
    assert_eq!(
        engine.state_of("c-other").unwrap().status,
        ServiceStatus::Stopped,
        "工作目录不吻合的存活进程组不应被接管"
    );
    let json = std::fs::read_to_string(&store).unwrap();
    assert!(!json.contains("runtime"), "不吻合的线索应作废清除");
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
    assert_eq!(engine.list().len(), 1, "旧格式存档应正常加载");
    assert_eq!(
        engine.state_of("c-old").unwrap().status,
        ServiceStatus::Stopped
    );
    let _ = std::fs::remove_file(&store);
}

/// 回归 P2-1：领头进程意外退出后，同组残留成员（孙进程）被 SIGTERM 清理。
/// `sleep 30 & /usr/bin/false`：shell（领头）退出码非 0，sleep 30 留在同组。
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
    let pgid = st.pid.expect("Running 态持有 pgid");

    // 等 shell 退出（Error）后，孙进程应在组清理信号后消亡
    wait_status(&engine, &id, 5, |s| matches!(s, ServiceStatus::Error)).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while group_alive(pgid) {
        assert!(
            std::time::Instant::now() < deadline,
            "残留孙进程未被清理（pgid={pgid}）"
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
}

/// 回归 P2-2：被接管进程意外消亡 → 落 Error 并按 RestartPolicy 重启（新会话
/// 由 waiter 监督，pgid 换新）。对齐原生崩溃语义，NoTerm 重启前后行为一致。
///
/// #[ignore]：开发沙箱会拦截对测试自建进程组的 killpg（连死组探测都返回
/// EPERM，signal_pg 保守视为存活），死亡无法模拟；真实环境（GUI/CI）可跑。
#[tokio::test(flavor = "multi_thread")]
#[ignore = "沙箱拦截组信号，死亡不可模拟；真实环境（GUI 手测/CI）可跑"]
async fn adopted_crash_follows_restart_policy() {
    let store = temp_store();
    // 短命进程（0.5s 后自然退出）：模拟"接管进程自行消亡"，看门狗应落
    // Error 并按策略重启。不用外部 killpg 制造崩溃——开发沙箱可能拒绝向
    // 独立进程组发信号（EPERM），signal_pg 会保守视为存活导致测试卡死
    let (_pid, pgid) = spawn_own_group_seconds_in(1, "/tmp").expect("spawn sleep");
    let content = format!(
        r#"{{"version":1,"projects":[{{"id":"c-adopted","name":"c-adopted","path":"/tmp","command":"sleep 60","env":{{}},"restart":"on_failure","tags":[],"stacks":[]}}],"runtime":{{"c-adopted":{{"pgid":{pgid},"started_at_ms":1234567890}}}}}}"#
    );
    std::fs::write(&store, content).unwrap();

    let engine = std::sync::Arc::new(Engine::load(store.clone()));
    assert_eq!(
        engine.state_of("c-adopted").unwrap().status,
        ServiceStatus::Running,
        "幸存进程应被接管"
    );
    engine.set_restart_delay(100);

    let watcher = tokio::spawn({
        let e = std::sync::Arc::clone(&engine);
        async move { e.run_adopt_watch().await }
    });

    // 进程 ~1s 后自然退出；看门狗（2s 周期）检测后应落 Error 并按策略重启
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
        // 轨迹先出现 error 再回到 running：崩溃落地 + 策略重启完成
        if seen.contains(&"error") && seen.last() == Some(&"running") && seen.len() >= 2 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "状态轨迹：{seen:?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let new_pgid = engine
        .state_of("c-adopted")
        .unwrap()
        .pid
        .expect("重启后持有新 pgid");
    assert_ne!(new_pgid, pgid, "重启应产生新会话");

    watcher.abort();
    let _ = engine.stop("c-adopted", noterm_engine::Actor::Gui).await;
    let _ = std::fs::remove_file(&store);
}

/// 回归评审 P1-2：接管进程忽略 SIGTERM 时，stop 走 SIGKILL 兜底后必须
/// 轮询确认组消亡并代发 Stopped——修复前单次探测误判"仍存活"，落入等
/// waiter 的分支（接管会话没有 waiter），5s 后误报停止超时、状态卡在
/// Running，且看门狗被 stop_req 永久跳过。
#[tokio::test(flavor = "multi_thread")]
async fn adopted_sigkill_stop_confirms_terminal_state() {
    let store = temp_store();
    // 忽略 TERM 的单进程 perl（与 lifecycle 的 sigkill_fallback 同款受害进程）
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
    // 给 perl 留出安装 SIG_IGN 的时间
    std::thread::sleep(std::time::Duration::from_millis(250));

    // 模拟应用重启：新引擎接管仍在运行的 perl
    let engine_b = Engine::load(store.clone());
    assert_eq!(
        engine_b.state_of("c-hold").unwrap().status,
        ServiceStatus::Running,
        "幸存进程应被接管"
    );
    let pgid = engine_b.state_of("c-hold").unwrap().pid.unwrap();
    engine_b.set_stop_grace(std::time::Duration::from_millis(500));

    let t0 = std::time::Instant::now();
    engine_b
        .stop("c-hold", noterm_engine::Actor::Gui)
        .await
        .expect("接管进程的 SIGKILL 停止必须确认成功（而非误报超时）");
    assert_eq!(
        engine_b.state_of("c-hold").unwrap().status,
        ServiceStatus::Stopped,
        "stop 成功后状态必须落到 Stopped"
    );
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(4),
        "KILL 兜底 + 轮询确认应远快于旧的 5s 误报路径: {:?}",
        t0.elapsed()
    );

    // 组确实消亡
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while group_alive(pgid) {
        assert!(
            std::time::Instant::now() < deadline,
            "SIGKILL 后接管进程组仍存活（pgid={pgid}）"
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let _ = std::fs::remove_file(&store);
}

/// 回归 P2-4：损坏存档先备份为 .bak，返回空引擎而非静默覆盖丢配置。
#[test]
fn corrupt_store_is_backed_up_as_bak() {
    let store = temp_store();
    std::fs::write(&store, "{ not valid json !!!").unwrap();
    let engine = Engine::load(store.clone());
    assert_eq!(engine.list().len(), 0, "坏档应返回空引擎");
    assert!(
        std::fs::read_to_string(store.with_extension("json.bak")).is_ok(),
        "坏档应保留为 .bak"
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
        // 原宿主停止真实进程，接管者通过自己的观察任务发现进程退出。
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
        assert_eq!(after.seq, before.seq, "旧接管任务在人工操作后继续启动");
    }
}
