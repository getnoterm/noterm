//! NoTerm MCP 瘦客户端（stdio transport）。
//!
//! 架构铁律（AGENTS.md）：本二进制不经任何本地状态——所有操作经本地 HTTP API
//! 与 GUI 进程内的 Engine 实例对话，状态权威源唯一。GUI 未运行时所有工具
//! 返回友好错误（决策 (a)），引导用户先打开 NoTerm。
//!
//! 工具面约定：删除项目刻意不暴露给 Agent——不可逆操作留给用户在 GUI 里
//! 确认；将来若必须开放，需先设计确认机制，不要当遗漏补上。
//!
//! 配置发现：优先环境变量 `NOTERM_API_TOKEN` / `NOTERM_API_PORT`，
//! 否则读 GUI 默认落盘的令牌文件（macOS 应用数据目录）并使用默认端口。

use std::sync::Arc;
use std::time::Duration;

use rmcp::{
    ServerHandler, ServiceExt, handler::server::wrapper::Parameters, schemars, tool, tool_handler,
    tool_router, transport::stdio,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// 与 noterm-server::DEFAULT_PORT 保持一致（刻意不依赖该 crate，保持瘦客户端）
const DEFAULT_PORT: u16 = 19858;

/// GUI 未运行 / API 不可达时的统一提示（Phase 2 决策 (a)）
const NO_TERM_HINT: &str = "无法连接 NoTerm 本地服务：请先打开 NoTerm 应用";

/// 请求超时提示：连接是通的（应用在跑），但操作慢于 15s 客户端上限
/// （stop 的 4s 宽限 + 5s 终态等待、restart 再加 spawn，慢机可逼近）。
/// 与连接失败分开，避免误导 Agent 去查一个明明开着的应用
const TIMEOUT_HINT: &str =
    "NoTerm 已连接但请求超时：操作仍在进行，请稍后重试或用 noterm_list 查询状态";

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
            // 新 id 数据目录优先；旧 id（run.noterm.app）目录仅在未重启过新版
            // App 的过渡期兜底（App 启动即迁移，见 src-tauri lib.rs）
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
            // 引擎 API 恒在 127.0.0.1：禁环境代理，http_proxy 会劫持回环请求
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
            // 归因标识：动态时间线据此把 MCP 操作与裸 API 调用区分开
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
            .map_err(|e| format!("响应解析失败: {e}"))?;
        if value["ok"] == json!(true) {
            Ok(value["data"].clone())
        } else {
            Err(value["error"]["message"]
                .as_str()
                .unwrap_or("未知错误")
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

/// 统一渲染：成功输出 data 的 pretty JSON；失败输出 ok:false 结构
/// （不把业务失败上抛为 MCP 工具错误，Agent 侧更好读）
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
    /// 项目 id（先用 noterm_list 查询获得）
    id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LogsParams {
    /// 项目 id
    id: String,
    /// 返回最近多少行（默认 200，上限 2000）
    n: Option<u32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CreateParams {
    /// 项目名称（如"官网前端"，不能为空）
    name: String,
    /// 项目工作目录（绝对路径）
    path: String,
    /// 启动命令（shell 模式执行，如 `npm run dev`）
    command: String,
    /// 环境变量（可选）
    env: Option<std::collections::BTreeMap<String, String>>,
    /// 访问入口 URL（可选；不填则引擎从启动日志自动识别）
    url: Option<String>,
    /// 备注（可选，卡片与列表副行展示用途）
    note: Option<String>,
    /// 分组标签（可选，侧栏筛选用）
    tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct UpdateParams {
    /// 项目 id（先用 noterm_list 查询获得）
    id: String,
    /// 新的项目名称（不传保持不变）
    name: Option<String>,
    /// 新的工作目录（不传保持不变）
    path: Option<String>,
    /// 新的启动命令（不传保持不变）
    command: Option<String>,
    /// 环境变量整体替换（不传保持不变）
    env: Option<std::collections::BTreeMap<String, String>>,
    /// 访问入口 URL；传空字符串清除（不传保持不变）
    url: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CliReportParams {
    /// 安装的 CLI 可执行名（如 gh / claude；不能为空）
    name: String,
    /// 包管理器包名（可选；scoped 包与 bin 名不同时尤其有用，如 @anthropic-ai/claude-code）
    package: Option<String>,
    /// 安装的版本（可选）
    version: Option<String>,
    /// 来源提示（可选："npm" / "homebrew" / "cargo" / "pipx" / "go" / "standalone"）
    source: Option<String>,
    /// 执行安装的 Agent 名（可选，默认 "MCP"）
    agent: Option<String>,
}

#[tool_router]
impl NoTermMcp {
    #[tool(description = "列出 NoTerm 管理的全部本地服务项目及实时状态")]
    async fn noterm_list(&self) -> String {
        render(self.api.get("/api/projects").await)
    }

    #[tool(description = "创建（注册）一个新的本地服务项目，返回新项目 id")]
    async fn noterm_create(&self, Parameters(p): Parameters<CreateParams>) -> String {
        if p.name.trim().is_empty() {
            return render(Err("项目名称不能为空".into()));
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
            // 手动填写的访问入口永不被自动识别覆盖（"填过即记住"）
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
        description = "修改项目配置：只传需要修改的字段，其余保持原值；运行中的服务下次启动生效"
    )]
    async fn noterm_update(&self, Parameters(p): Parameters<UpdateParams>) -> String {
        if p.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
            return render(Err("项目名称不能为空".into()));
        }
        // 以当前配置为底版合并，防止只传单字段时把其余字段清空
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
            // 手动改动访问入口后转为人工管理，不再被自动识别覆盖；空串 = 清除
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

    #[tool(description = "启动指定的本地服务项目")]
    async fn noterm_start(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.post(&format!("/api/projects/{id}/start")).await)
    }

    #[tool(description = "停止指定的本地服务项目（先优雅退出，超时强杀）")]
    async fn noterm_stop(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.post(&format!("/api/projects/{id}/stop")).await)
    }

    #[tool(description = "重启指定的本地服务项目（未运行时等效于启动）")]
    async fn noterm_restart(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.post(&format!("/api/projects/{id}/restart")).await)
    }

    #[tool(description = "查询单个项目的详情：状态 / pid / 端口 / 路径 / 启动命令 / 访问入口")]
    async fn noterm_status(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        render(self.api.get(&format!("/api/projects/{id}")).await)
    }

    #[tool(description = "拉取项目最近的日志输出")]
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

    #[tool(description = "获取项目的访问入口 URL（未配置时返回手动填写指引）")]
    async fn noterm_url(&self, Parameters(IdParams { id }): Parameters<IdParams>) -> String {
        match self.api.get(&format!("/api/projects/{id}")).await {
            Ok(snapshot) => match snapshot["config"]["url"].as_str() {
                Some(url) => url.to_string(),
                None => {
                    "该项目未配置访问入口：请在 NoTerm 详情页「编辑配置」中填写一次".to_string()
                }
            },
            Err(e) => render(Err(e)),
        }
    }

    #[tool(
        description = "列出本机已安装的 CLI 工具清单（名称/来源/版本/最新版/安装归因）。安装新 CLI 前先调用此工具查询，避免重复安装"
    )]
    async fn noterm_cli_list(&self) -> String {
        render(self.api.get("/api/cli").await)
    }

    #[tool(
        description = "安装 CLI 工具后调用此工具上报安装记录（让用户在 NoTerm 里看到是谁装的）。只上报工具名与版本，不要上报命令原文或环境信息"
    )]
    async fn noterm_cli_report_install(
        &self,
        Parameters(p): Parameters<CliReportParams>,
    ) -> String {
        if p.name.trim().is_empty() {
            return render(Err("name 不能为空".into()));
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

// 握手 serverInfo 由宏生成：name = "noterm"，version 自动取
// env!("CARGO_PKG_VERSION")（rmcp tool_handler 对缺省 version 的行为）——
// 不写 version 字面量的原因：宏参数经 darling 解析为 String，只接受字符串
// 字面量，env!() 表达式或 const 路径都编译不过；硬编码字面量则会随发版
// 漂移（0.9.0 时代曾残留 "0.1.0"）。下方 impl 不手写 get_info——手写版本
// 会让 has_method 短路掉宏注入，name/version/instructions 三个参数全部
// 静默失效（instructions 至今没发出去过即此因）。
#[tool_handler(
    name = "noterm",
    instructions = "NoTerm：管理用户本机的开发服务与 CLI 工具清单。项目管理：先调 noterm_list 获取项目 id；修改项目只需传要改的字段。CLI 工具：安装新 CLI 前先调 noterm_cli_list 避免重复安装，装完调 noterm_cli_report_install 上报安装记录（让用户看到是谁装的）。若所有工具都报无法连接，请提示用户先打开 NoTerm 桌面应用。"
)]
impl ServerHandler for NoTermMcp {}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let service = NoTermMcp::new().serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
