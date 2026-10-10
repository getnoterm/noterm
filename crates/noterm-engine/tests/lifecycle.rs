//! 引擎生命周期集成测试。
//!
//! 覆盖 Phase 1 验收标准的边界场景：
//! - 优雅退出：SIGTERM 生效路径
//! - SIGTERM 被忽略时升级 SIGKILL 兜底
//! - 进程组整体杀灭，无孤儿残留
//! - 意外退出归类 Error、正常结束归类 Stopped
//! - 日志环形缓冲回看
//! - 配置持久化 roundtrip + 删除运行中项目自动停机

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
        restart: RestartPolicy::Never,
        tags: Vec::new(),
        stacks: Vec::new(),
    }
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
            panic!("等待状态超时：当前 {:?}（id {id}）", st.status);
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
            assert!(st.pid.is_none(), "结束后 pid 应清空");
            break;
        }
        // echo 的 waiter 已在 start 内部挂上；此间只可能有 Starting→Running→Stopped
        assert_ne!(st.status, ServiceStatus::Error, "不应报错：{:?}", st);
        assert!(Instant::now() < deadline, "未在期限内正常退出");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // 正常退出不允许再 stop（幂等语义：明确报 NotRunning）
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

/// 非常驻命令（sleep）在用户 stop 时收到 TERM 即刻死亡——优雅退出主路径
#[tokio::test(flavor = "multi_thread")]
async fn graceful_stop_uses_sigterm_and_cleans_group() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&engine, &id, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;

    let pgid = engine.state_of(&id).unwrap().pid.expect("running 应带 pid");

    let t0 = Instant::now();
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap(); // grace 用默认值也行，但为了用例速度单独覆盖
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "TERM 主路径应远快于超时兜底"
    );

    assert!(
        !group_alive(pgid),
        "进程组内仍有存活成员（孤儿残留！pgid={pgid}）"
    );
}

/// 忽略 SIGTERM 的服务必须被 SIGKILL 兜底干掉。
///
/// 受害进程用单进程 perl：启动即安装 SIG_IGN，规避解释器慢启动窗口的竞态。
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
    // 等 Running 并给 perl 留出完成自身初始化的时间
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

    // 升级必然晚于 grace；且整体不能拖到外层 5s 终态上限之后太久
    assert!(
        elapsed >= Duration::from_millis(550),
        "过早返回说明没走宽限期: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(4),
        "KILL 兜底后应及时落定: {elapsed:?}"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while group_alive(pgid) {
        assert!(
            Instant::now() < deadline,
            "SIGKILL 后进程组仍存活（pgid={pgid}）"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(engine.state_of(&id).unwrap().status, ServiceStatus::Stopped);
}

/// shell 同时拉起多个后台子进程：stop 必须整组歼灭，无任何孤儿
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
    tokio::time::sleep(Duration::from_millis(150)).await; // 让子进程确实起来

    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();

    // 进程组的生命周期 = 最长存活成员的寿命；
    // 组消失 ⇔ 所有成员（含三个 sleep）全部死亡 ⇒ 无孤儿
    let deadline = Instant::now() + Duration::from_secs(3);
    while group_alive(pgid) {
        assert!(
            Instant::now() < deadline,
            "组内仍有存活进程（孤儿残留 pgid={pgid}）"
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
    assert!(joined.contains("alpha"), "缺少 stdout 回放: {joined}");
    assert!(joined.contains("beta"));
    assert!(joined.contains("$ "), "应记录启动命令本身");
}

/// 事件顺序冒烟：Starting(pid=None) → Running(pid=Some)，且 start 同步可见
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
        "事件应为 Starting→Running 有序：{events:?}"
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

    // Error 态允许再次 start（修复配置/临时故障后的常规操作）
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let st = wait_status(&engine, &id, Duration::from_secs(3), |s| {
        matches!(s, ServiceStatus::Running | ServiceStatus::Error)
    })
    .await;
    // exit 1 会立刻再次失败；到达哪个状态都行，关键是 start 没有被拒绝
    assert!(matches!(st, ServiceStatus::Running | ServiceStatus::Error));
}

/// 回归：前端新建表单不带 id（由引擎生成），反序列化不得报 missing field `id`
#[test]
fn config_without_id_deserializes() {
    let json = r#"{
        "name": "remotion",
        "path": "/Users/x/remotion-fix",
        "command": "npm run dev",
        "env": {}
    }"#;
    let cfg: ProjectConfig = serde_json::from_str(json).expect("无 id 也应可反序列化");
    assert_eq!(cfg.id, "");
    assert_eq!(cfg.name, "remotion");
}

#[tokio::test(flavor = "multi_thread")]
async fn add_project_without_id_generates_one() {
    let engine = Engine::default();
    let mut c = cfg("exit 1");
    c.id.clear(); // 模拟前端表单：id 为空
    let id = engine.add_project(c).await.unwrap();
    assert!(!id.is_empty(), "引擎应自动生成 id");
    assert_eq!(engine.list().len(), 1);
}

/// P1-2 崩溃自动重启：OnFailure 下意外崩溃被反复拉起，连崩预算耗尽后放弃并留下可读信息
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
        if st
            .message
            .as_deref()
            .is_some_and(|m| m.contains("已停止自动重启"))
        {
            assert_eq!(st.status, ServiceStatus::Error);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "连崩预算未在期限内耗尽：{:?}",
            st
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// OnFailure 不救"正常退出"：脚本跑完就停，不拉起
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
        "正常退出不应被自动重启"
    );
}

/// Always 策略连"正常退出"也拉起；反复即退同样耗尽预算后放弃（终态 Stopped）
#[tokio::test(flavor = "multi_thread")]
async fn always_policy_restarts_clean_exit_but_gives_up_on_loop() {
    let engine = Engine::default();
    engine.set_restart_delay(10);
    let mut c = cfg("/usr/bin/true"); // macOS 的 true 在 /usr/bin，/bin 下没有
    c.restart = RestartPolicy::Always;
    let id = engine.add_project(c).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let st = engine.state_of(&id).unwrap();
        if st
            .message
            .as_deref()
            .is_some_and(|m| m.contains("已停止自动重启"))
        {
            assert_eq!(st.status, ServiceStatus::Stopped);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Always 策略未在期限内收口：{:?}",
            st
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// 主动 stop 永不触发自动重启（即使策略开启）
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
        "手动停止后不得自动重启"
    );
}

/// 退出清理（P1）：stop_all 并发停掉全部运行中服务，未运行的自动跳过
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
            "stop_all 后项目 {id} 应已停止"
        );
    }
    // 空引擎上重复调用应安全幂等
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
    assert_eq!(list.len(), 2, "恢复的项目数量不符");
    assert_eq!(list[0].config.id, a);
    assert_eq!(list[1].config.id, b);
    assert!(
        reloaded
            .list()
            .iter()
            .all(|s| s.state.status == ServiceStatus::Stopped)
    );

    // 删除运行中的项目：先停后删，不留活口
    reloaded.start(&b, noterm_engine::Actor::Gui).await.unwrap();
    wait_status(&reloaded, &b, Duration::from_secs(3), |s| {
        *s == ServiceStatus::Running
    })
    .await;
    reloaded.remove_project(&b).await.unwrap();
    assert!(reloaded.state_of(&b).is_err(), "删除后项目应从注册表移除");
    assert_eq!(reloaded.list().len(), 1, "列表应只剩项目 a");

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
    assert_eq!(stacks.len(), 2, "应识别出 Node.js 与 Docker");
    assert_eq!(stacks[0].name, "Node.js");
    assert_eq!(stacks[0].version.as_deref(), Some("22.14.0"));
    assert_eq!(stacks[1].name, "Docker");

    // 更新到无清单的目录后应重新探测为空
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

    // 旧版持久化文件：项目不带 stacks 字段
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
        .expect("项目应被恢复");
    assert_eq!(
        snapshot.config.stacks,
        vec![noterm_engine::StackInfo::new("Rust")],
        "载入时应对旧存档补探测技术栈"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// 回归 P1-1：输出含无效 UTF-8 的行不再让日志管道哑火。
/// printf 输出 0xFF 0xFE（非法 UTF-8）后跟正常行，两条都应被记录；
/// 修复前 lines() 在首行即 InvalidData 退出，后续日志全部丢失。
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
        "无效 UTF-8 之后的好行必须仍在（管道未哑火）: {joined}"
    );
    assert!(
        joined.contains("bad:"),
        "非法字节行应 lossy 保留可读前缀: {joined}"
    );
}

/// 回归 P1-2：进程恰在 stop 判定与取 pgid 之间自行退出时，
/// stop 返回 Ok 且状态为终态，而不是 expect panic。
/// 短命进程 + 立即 stop 高频制造竞态窗口；循环多次提高命中概率。
#[tokio::test(flavor = "multi_thread")]
async fn stop_race_with_self_exit_returns_ok_not_panic() {
    for _ in 0..8 {
        let engine = Engine::default();
        let id = engine.add_project(cfg("/bin/sleep 0.05")).await.unwrap();
        let _ = engine.start(&id, noterm_engine::Actor::Gui).await;
        // 不等状态：立即请求停止，与进程自然退出赛跑
        let res = engine.stop(&id, noterm_engine::Actor::Gui).await;
        match res {
            Ok(st) => {
                assert!(
                    matches!(st.status, ServiceStatus::Stopped | ServiceStatus::Running),
                    "stop Ok 应返回终态或在途态：{:?}",
                    st.status
                );
                if st.status == ServiceStatus::Running {
                    // waiter 尚未落地（宽限等待中），再等它落定
                    let final_st = wait_status(&engine, &id, Duration::from_secs(5), |s| {
                        !matches!(s, ServiceStatus::Running | ServiceStatus::Starting)
                    })
                    .await;
                    assert_eq!(final_st, ServiceStatus::Stopped);
                }
            }
            Err(e) => {
                // NotRunning（进程已先退）也是合法竞态结果
                assert!(
                    matches!(e, noterm_engine::EngineError::NotRunning),
                    "非预期错误：{e:?}"
                );
            }
        }
    }
}

/// 回归评审 P1-1：不同项目的启停持各自 op 锁、会并发走到 persist，
/// 交错的 tmp 写入 + rename 曾可能提交被截断的半档（下次启动回退 .bak
/// = 丢全部项目配置）。持久化互斥后，任何时刻读到的存档都必须是完整 JSON。
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_lifecycle_keeps_store_valid() {
    let dir = std::env::temp_dir().join(format!("noterm-persist-race-{}", new_id()));
    let path = dir.join("projects.json");
    let engine = std::sync::Arc::new(Engine::new(Some(path.clone())));

    let a = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    let b = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();

    for _ in 0..6 {
        // 两个项目的 start 并发（各自的 op 锁互不阻塞 → persist 并发）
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

        // stop 与对方的 start 再交错一轮，抬高 persist 频率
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
            .expect("存档必须是完整 JSON（persist 互斥被破坏）");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// 评审 P2：调用方自带 id 撞车 → IdExists（HTTP 层映射 409），而非 NotFound/404
#[tokio::test(flavor = "multi_thread")]
async fn duplicate_custom_id_conflicts() {
    let engine = Engine::default();
    let mut c = cfg("true");
    c.id = "dup-1".into();
    engine.add_project(c.clone()).await.unwrap();
    let err = engine.add_project(c).await.unwrap_err();
    assert!(
        matches!(err, noterm_engine::EngineError::IdExists(_)),
        "撞 id 应报 IdExists：{err:?}"
    );
}

/// 评审 P2：id 会拼进日志文件名与 URL 路径段，非法形式（路径逃逸/分隔符）直接拒绝
#[tokio::test(flavor = "multi_thread")]
async fn invalid_custom_id_rejected() {
    let engine = Engine::default();
    for bad in ["../evil", "a/b", "a b", "id?x"] {
        let mut c = cfg("true");
        c.id = bad.into();
        assert!(
            engine.add_project(c).await.is_err(),
            "非法 id 应被拒绝：{bad}"
        );
    }
    assert_eq!(engine.list().len(), 0);
    // 合法形式照常放行（引擎自生成的 id 即 16 位 hex）
    let mut c = cfg("true");
    c.id = "demo-http_1".into();
    assert_eq!(engine.add_project(c).await.unwrap(), "demo-http_1");
}

/// 评审 P2：update 与 add 同口径拒绝空名（HTTP API 是第一人格，不能只靠前端表单）
#[tokio::test(flavor = "multi_thread")]
async fn update_rejects_empty_name() {
    let engine = Engine::default();
    let id = engine.add_project(cfg("true")).await.unwrap();
    let mut c = cfg("true");
    c.id = id.clone();
    c.name = "   ".into();
    let err = engine.update_project(c).await.unwrap_err();
    assert!(
        err.to_string().contains("项目名称不能为空"),
        "空名 update 应被拒绝：{err:?}"
    );
}

/// 评审 P2：日志行带引擎级单调 seq（前端启动回填与实时流按它去重）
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
    assert!(seqs.iter().all(|s| *s > 0), "seq 应从 1 起算：{seqs:?}");
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    assert_eq!(seqs, sorted, "回放顺序的 seq 应严格递增：{seqs:?}");
}

/// 评审 P3：halt_all 是退出路径的信号级快停——不等终态、组仍须短期内全灭
#[tokio::test(flavor = "multi_thread")]
async fn halt_all_kills_running_groups_quickly() {
    let engine = Engine::default();
    let a = engine.add_project(cfg("/bin/sleep 60")).await.unwrap();
    let b = engine.add_project(cfg("/bin/sleep 61")).await.unwrap();
    engine.start(&a, noterm_engine::Actor::Gui).await.unwrap();
    let pgid_a = engine.state_of(&a).unwrap().pid.expect("running 带 pid");
    let pgid_b = engine
        .start(&b, noterm_engine::Actor::Gui)
        .await
        .unwrap()
        .pid
        .expect("start 返回 Running 态");

    let t0 = Instant::now();
    engine.halt_all().await;
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "halt_all 不应被终态确认拖住: {:?}",
        t0.elapsed()
    );

    for pgid in [pgid_a, pgid_b] {
        let deadline = Instant::now() + Duration::from_secs(3);
        while group_alive(pgid) {
            assert!(
                Instant::now() < deadline,
                "halt 后进程组仍存活（pgid={pgid}）"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
}

/// 领头进程响应 TERM，子进程忽略 TERM：停止必须等待整组退出。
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
        assert!(Instant::now() < deadline, "子进程尚未就绪");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let result = engine.stop(&id, noterm_engine::Actor::Gui).await;
    let alive = group_alive(pgid);
    // 断言失败时也清理本用例的进程组。
    if alive {
        unsafe {
            libc::killpg(pgid as i32, libc::SIGKILL);
        }
    }
    assert_eq!(result.unwrap().status, ServiceStatus::Stopped);
    assert!(!alive, "停止成功后仍有子进程存活");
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
        "停止后旧任务仍然重启"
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
    assert_eq!(state.seq, seq, "旧任务在人工启动并停止后重新启动");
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
