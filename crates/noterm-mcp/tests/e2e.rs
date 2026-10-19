//! End-to-end test: a real noterm-server host + the real noterm-mcp binary,
//! through a full stdio JSON-RPC session (initialize → tools/list → tools/call)

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const TOKEN: &str = "e2e-token";

async fn spawn_api() -> (u16, Arc<noterm_engine::Engine>, String) {
    let engine = Arc::new(noterm_engine::Engine::new(None));
    let project = noterm_engine::ProjectConfig {
        id: String::new(),
        name: "demo-api".into(),
        note: None,
        path: "/tmp".into(),
        command: "sleep 60".into(),
        env: Default::default(),
        url: Some("http://localhost:3000".into()),
        url_auto: false,
        no_ui: false,
        restart: noterm_engine::RestartPolicy::Never,
        tags: Vec::new(),
        stacks: Vec::new(),
    };
    let id = engine.add_project(project).await.unwrap();

    let router = noterm_server::build_router(Arc::clone(&engine), TOKEN.to_string());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let _ = noterm_server::serve(router, port).await;
    });
    (port, engine, id)
}

fn spawn_mcp(port: u16) -> tokio::process::Child {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_noterm-mcp"))
        .env("NOTERM_API_PORT", port.to_string())
        .env("NOTERM_API_TOKEN", TOKEN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 noterm-mcp 子进程")
}

#[tokio::test]
async fn mcp_stdio_end_to_end() {
    let (port, _engine, project_id) = spawn_api().await;
    let mut child = spawn_mcp(port);
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());

    async fn send(stdin: &mut tokio::process::ChildStdin, line: Value) {
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
    }

    async fn read_response(reader: &mut BufReader<tokio::process::ChildStdout>) -> Value {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
            .await
            .expect("读响应超时（MCP 子进程无响应）")
            .expect("MCP 子进程 stdout 关闭");
        serde_json::from_str(&line).expect("MCP 响应不是合法 JSON")
    }

    async fn call_tool(
        stdin: &mut tokio::process::ChildStdin,
        reader: &mut BufReader<tokio::process::ChildStdout>,
        id: u64,
        name: &str,
        arguments: Value,
    ) -> String {
        send(
            stdin,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
        )
        .await;
        let response = read_response(reader).await;
        assert_eq!(response["id"], json!(id), "响应 id 不匹配: {response}");
        assert!(
            response["result"]["content"][0]["text"].is_string(),
            "工具响应缺 content 文本: {response}"
        );
        response["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    // 1. initialize
    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "e2e-test", "version": "0" }
            }
        }),
    )
    .await;
    let initialized = read_response(&mut reader).await;
    assert_eq!(initialized["id"], json!(1));
    assert!(
        initialized["result"]["serverInfo"]["name"].is_string(),
        "initialize 缺 serverInfo: {initialized}"
    );
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;

    // 2. tools/list: all nine tools present
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    let tools = read_response(&mut reader).await;
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "noterm_list",
        "noterm_create",
        "noterm_update",
        "noterm_start",
        "noterm_stop",
        "noterm_restart",
        "noterm_status",
        "noterm_logs",
        "noterm_url",
        "noterm_cli_list",
        "noterm_cli_report_install",
    ] {
        assert!(
            names.contains(&expected),
            "缺工具 {expected}，实际: {names:?}"
        );
    }

    // 3. noterm_list: lists the GUI-side projects (proof of the single source of truth)
    let text = call_tool(&mut stdin, &mut reader, 3, "noterm_list", json!({})).await;
    assert!(text.contains("demo-api"), "noterm_list 应含项目名: {text}");

    // 4. noterm_status / noterm_url
    let text = call_tool(
        &mut stdin,
        &mut reader,
        4,
        "noterm_status",
        json!({ "id": project_id }),
    )
    .await;
    assert!(text.contains("stopped"), "status 应为 stopped: {text}");
    let text = call_tool(
        &mut stdin,
        &mut reader,
        5,
        "noterm_url",
        json!({ "id": project_id }),
    )
    .await;
    assert!(
        text.contains("http://localhost:3000"),
        "url 应返回访问入口: {text}"
    );

    // 5. noterm_start → state becomes running (a real child process); then noterm_stop
    let text = call_tool(
        &mut stdin,
        &mut reader,
        6,
        "noterm_start",
        json!({ "id": project_id }),
    )
    .await;
    assert!(text.contains("running"), "start 后应为 running: {text}");
    let text = call_tool(
        &mut stdin,
        &mut reader,
        7,
        "noterm_stop",
        json!({ "id": project_id }),
    )
    .await;
    assert!(text.contains("stopped"), "stop 后应为 stopped: {text}");

    // 6. noterm_restart: equivalent to start when not running, back to running
    let text = call_tool(
        &mut stdin,
        &mut reader,
        8,
        "noterm_restart",
        json!({ "id": project_id }),
    )
    .await;
    assert!(text.contains("running"), "restart 后应为 running: {text}");
    let text = call_tool(
        &mut stdin,
        &mut reader,
        9,
        "noterm_stop",
        json!({ "id": project_id }),
    )
    .await;
    assert!(text.contains("stopped"), "restart 后也应可正常停止: {text}");

    // 7. noterm_logs
    let text = call_tool(
        &mut stdin,
        &mut reader,
        10,
        "noterm_logs",
        json!({ "id": project_id, "n": 50 }),
    )
    .await;
    let logs: Value = serde_json::from_str(&text).expect("logs 应为 JSON 数组");
    assert!(logs.is_array());

    // 8. A nonexistent project → a readable error
    let text = call_tool(
        &mut stdin,
        &mut reader,
        11,
        "noterm_status",
        json!({ "id": "nope" }),
    )
    .await;
    assert!(
        text.contains("project not found"),
        "未知项目应返回可读错误: {text}"
    );

    // 9. noterm_create: registers a new project (with note/tags) and returns the generated id
    let text = call_tool(
        &mut stdin,
        &mut reader,
        12,
        "noterm_create",
        json!({
            "name": "mcp-created",
            "path": "/tmp",
            "command": "sleep 30",
            "url": "http://localhost:9917",
            "note": "由 Agent 创建的演示项目",
            "tags": ["agent", "demo"]
        }),
    )
    .await;
    let created: Value = serde_json::from_str(&text).expect("create 应返回 JSON");
    let new_id = created["id"]
        .as_str()
        .expect("create 应返回项目 id")
        .to_string();
    assert!(!new_id.is_empty(), "create 应返回非空 id: {text}");

    // 10. noterm_update: pass only command; the other fields must keep their values
    let text = call_tool(
        &mut stdin,
        &mut reader,
        13,
        "noterm_update",
        json!({ "id": new_id, "command": "sleep 31" }),
    )
    .await;
    assert!(text.contains("updated"), "update 应成功: {text}");
    let text = call_tool(
        &mut stdin,
        &mut reader,
        14,
        "noterm_status",
        json!({ "id": new_id }),
    )
    .await;
    assert!(text.contains("sleep 31"), "命令应已更新: {text}");
    assert!(text.contains("mcp-created"), "未传的名称应保持不变: {text}");
    assert!(
        text.contains("http://localhost:9917"),
        "未传的访问入口应保持不变: {text}"
    );
    assert!(
        text.contains("由 Agent 创建的演示项目"),
        "create 传入的备注应保留: {text}"
    );
    assert!(text.contains("agent"), "create 传入的标签应保留: {text}");

    // 11. noterm_update: an empty url string clears it, then manual-setup guidance applies
    let text = call_tool(
        &mut stdin,
        &mut reader,
        15,
        "noterm_update",
        json!({ "id": new_id, "url": "" }),
    )
    .await;
    assert!(text.contains("updated"), "清除 url 应成功: {text}");
    let text = call_tool(
        &mut stdin,
        &mut reader,
        16,
        "noterm_url",
        json!({ "id": new_id }),
    )
    .await;
    assert!(
        text.contains("no access URL configured"),
        "清除后应返回手动填写指引: {text}"
    );

    // Wrap up: kill the MCP child process (sleep 60 was already stopped)

    // 12. CLI loop: report an install → immediately visible in the inventory (high-confidence agent attribution)
    let text = call_tool(
        &mut stdin,
        &mut reader,
        14,
        "noterm_cli_report_install",
        json!({
            "name": "e2e-cli",
            "package": "e2e-cli",
            "version": "0.1.0",
            "source": "npm",
            "agent": "E2E Agent"
        }),
    )
    .await;
    assert!(text.contains("recorded"), "上报应成功: {text}");
    assert!(text.contains("agent"), "归因应为 agent 级: {text}");

    // 13. noterm_cli_list: the just-reported tool and version are in the inventory
    let text = call_tool(&mut stdin, &mut reader, 15, "noterm_cli_list", json!({})).await;
    assert!(text.contains("e2e-cli"), "清单应含上报的工具: {text}");
    assert!(text.contains("0.1.0"), "清单应含上报版本: {text}");
    assert!(text.contains("E2E Agent"), "清单应含 Agent 归因: {text}");

    let _ = child.kill().await;
}

#[tokio::test]
async fn mcp_reports_missing_backend_friendly() {
    // No API host: MCP tools must return guidance rather than crash
    let mut child = spawn_mcp(1); // 端口 1 不会有服务
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());

    async fn send(stdin: &mut tokio::process::ChildStdin, line: Value) {
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
    }

    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "e2e-test", "version": "0" }
            }
        }),
    )
    .await;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
        .await
        .expect("initialize 超时")
        .unwrap();
    send(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;

    send(
        &mut stdin,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "noterm_list", "arguments": {} }
        }),
    )
    .await;
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut response))
        .await
        .expect("tools/call 超时")
        .unwrap();
    let value: Value = serde_json::from_str(&response).unwrap();
    let text = match value
        .pointer("/result/content/0/text")
        .and_then(|t| t.as_str())
    {
        Some(t) => t,
        None => panic!("响应结构异常: {value}"),
    };
    assert!(
        text.contains("open the NoTerm app first"),
        "后端缺失应返回引导文案: {text}"
    );

    let _ = child.kill().await;
}
