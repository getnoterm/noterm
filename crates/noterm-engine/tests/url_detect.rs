//! Phase 3 访问入口识别集成测试：
//! 日志解析学习 URL、手动优先永不覆盖、url_auto 重启跟踪、停止时惰性持久化

use std::sync::Arc;
use std::time::Duration;

use noterm_engine::{ConfigEvent, Engine, ProjectConfig, RestartPolicy, new_id};

/// 用 perl 模拟服务输出（往 stderr 打印带 0.0.0.0 URL 的启动行，复刻
/// python http.server / Uvicorn 的真实格式）。不用 python3：CLT 冷启动
/// 慢导致测试竞态（见进度记录踩坑条目）；框架格式细节由 url_detect 单测覆盖。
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

    // 应收到 ConfigEvent 广播，且 URL 已归一化为 localhost
    let event: ConfigEvent = tokio::time::timeout(Duration::from_secs(5), config_rx.recv())
        .await
        .expect("未在超时内收到 ConfigEvent")
        .unwrap();
    assert_eq!(event.project_id, id);
    assert_eq!(event.url.as_deref(), Some("http://localhost:8923"));

    // 列表快照同步可见 + 标记为自动识别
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

    // 停止触发惰性持久化；重新 load 后 URL 仍在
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
    cfg.url = Some("http://localhost:9999".into()); // 用户手动填写
    cfg.url_auto = false;
    let id = engine.add_project(cfg).await.unwrap();

    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();

    // 运行中的日志不应改变手动 URL，也不应发出 ConfigEvent
    let state = engine.state_of(&id).unwrap();
    assert_eq!(state.status, noterm_engine::ServiceStatus::Running);
    let no_event = tokio::time::timeout(Duration::from_millis(500), config_rx.recv()).await;
    assert!(no_event.is_err(), "手动 URL 存在时不应发出 ConfigEvent");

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

    // 第一次启动学到 8925
    let id = engine.add_project(url_server_cfg(8925)).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), config_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.url.as_deref(), Some("http://localhost:8925"));
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();
    let _ = config_rx.try_recv();

    // 第二次启动同项目换端口（url_auto=true 应跟踪新端口）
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

/// 静默监听者：起真实 TCP 监听（端口 0 由内核分配），stdout 只打一行 PORT=，
/// 不打印任何可被日志识别的 URL——专测端口探测兜底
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

    // 从日志读出内核分配的真实端口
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
            "未在期限内读到监听端口"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    // 探测兜底（进入 Running 3s 后）应以"自动"身份回填访问入口
    let event = tokio::time::timeout(Duration::from_secs(8), config_rx.recv())
        .await
        .expect("端口探测未回填访问入口")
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

/// HTTPS 日志入口应保留；新会话没有入口日志时仍允许重新探测端口。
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

/// No UI（无界面服务）：日志里明明有入口也不学习、端口探测也不回填——
/// 「打开」语义整个缺席（detail-optimization 原型 open_with 第三档）
#[tokio::test(flavor = "multi_thread")]
async fn no_ui_disables_url_learning_and_port_probe() {
    let store = std::env::temp_dir().join(format!("noterm-test-{}.json", new_id()));
    let engine = Arc::new(Engine::load(store.clone()));

    // 日志学习腿：同样会打入口日志的服务，no_ui 下必须保持 url=None
    let mut cfg = url_server_cfg(8931);
    cfg.no_ui = true;
    let id = engine.add_project(cfg).await.unwrap();
    engine.start(&id, noterm_engine::Actor::Gui).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        engine.list()[0].config.url.is_none(),
        "no_ui 服务不得从日志学习访问入口"
    );
    engine.stop(&id, noterm_engine::Actor::Gui).await.unwrap();

    // 端口探测腿：静默监听服务 + no_ui → 不回填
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
        "no_ui 服务不得经端口探测回填访问入口"
    );
    engine.stop(&id2, noterm_engine::Actor::Gui).await.unwrap();
    let _ = std::fs::remove_file(store);
}
