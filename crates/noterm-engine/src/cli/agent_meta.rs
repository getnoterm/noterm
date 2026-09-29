//! Agent 元数据探测（P1 循环 A）：登录态 + MCP 挂载名单。
//!
//! **纯本地文件读取**（std::fs + serde_json 解析），零子进程零网络——探测
//! 对象是各家 Agent 写在家目录的配置/凭据文件，与安装形态无关（npm 装的
//! `@anthropic-ai/claude-code` 与 curl|sh 落下的裸 bin `claude` 读写同一份
//! `~/.claude.json`——名录里同一家的一切身份形态共用同一个适配器，见
//! [`super::agent::meta_kind`] 的映射）。
//!
//! 适配器（主流 3 家 + 自举通道）：
//! - **Claude Code**：登录态 `~/.claude/.credentials.json` 存在即已登录；
//!   **文件缺失不判未登录**——凭据也可能存在 macOS Keychain（Claude Code
//!   双通道），拿不到就是 None=未知（诚实原则，不猜）。MCP 名单 =
//!   `~/.claude.json` 顶层 `mcpServers` 对象的键名。
//! - **Codex**：登录态 `~/.codex/auth.json` 存在且为非空对象即已登录
//!   （存在但空对象 = 明确的登出态）；MCP 名单 = `~/.codex/config.toml` 的
//!   `[mcp_servers.<name>]` 小节头——手写最小 TOML 解析（逐行扫小节头），
//!   **不引入 toml crate**（引擎依赖从简）；局限：行内表
//!   （`mcp_servers.x = {...}`）与数组表（`[[mcp_servers.x]]`）写法不覆盖
//!   （Codex 官方文档只用小节头形态，可接受）。
//! - **Gemini CLI**：登录态 `~/.gemini/oauth_creds.json` 存在即已登录；
//!   MCP 名单 = `~/.gemini/settings.json` 的 `mcpServers` 键名。
//! - **自举通道（第 4 路，覆盖其余一切）**：上述名单**含名为 `noterm` 的
//!   条目** = 该 Agent 已接入 NoTerm——这是我们自己挂进去的 MCP server，
//!   我们自己就是权威的数据点，不依赖任何第三方配置格式的解析完整性。
//!   前端据此在对应行出「已接入 NoTerm」徽标。
//!
//! 语义约定（诚实原则，UI-RULES §4/§6）：
//! - 文件不存在 = 对应字段 None（未知留尊严，不渲染，禁"未检查"式引导语）；
//!   `Some(vec![])` = 读了配置但没有任何挂载（诚实空态）。
//! - **每轮探测直接覆盖**（登录态会轮换、MCP 挂载随时增删——与 codesign
//!   的保旧语义相反：签名对的是不变的二进制文件，配置对的是随时可变的
//!   会话态，旧值无保留价值）。

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use super::CliTool;
use super::agent;

/// 元数据适配器（名录条目 → 家目录配置探测的分派键；映射表见
/// [`super::agent::meta_kind`]）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum AgentMetaKind {
    ClaudeCode,
    Codex,
    GeminiCli,
}

/// 一家 Agent 的探测结果（字段语义与 [`CliTool`] 同名字段一致）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AgentMeta {
    pub login_state: Option<bool>,
    pub mcp_servers: Option<Vec<String>>,
}

/// 一家适配器的两个探测点（全部纯 fs 读；`home` = 用户家目录）
pub(crate) fn probe(kind: AgentMetaKind, home: &Path) -> AgentMeta {
    match kind {
        AgentMetaKind::ClaudeCode => AgentMeta {
            login_state: file_exists(&home.join(".claude/.credentials.json")),
            mcp_servers: json_mcp_names(&home.join(".claude.json")),
        },
        AgentMetaKind::Codex => AgentMeta {
            login_state: codex_login(&home.join(".codex/auth.json")),
            mcp_servers: toml_mcp_names(&home.join(".codex/config.toml")),
        },
        AgentMetaKind::GeminiCli => AgentMeta {
            login_state: file_exists(&home.join(".gemini/oauth_creds.json")),
            mcp_servers: json_mcp_names(&home.join(".gemini/settings.json")),
        },
    }
}

/// 扫描管线尾部（run_cli_scan）的元数据回填：仅对 agent_confidence 有值的
/// 条目跑（其余工具没有可探的家目录配置——省 IO）；同一家适配器只读一次
/// 配置文件（npm/brew/独立安装并存的多条目共享结论）。纯 fs 读打包进
/// spawn_blocking（对齐扫描既有写法，别占共享 runtime 线程）。
pub(crate) async fn enrich(tools: &mut HashMap<String, CliTool>) {
    let home = std::env::var("HOME").unwrap_or_default();
    // HOME 缺失/为空时退出而非拿空串当根——相对 CWD 的探测路径只会产垃圾读
    if home.is_empty() {
        return;
    }
    enrich_with_home(tools, Path::new(&home)).await;
}

/// [`enrich`] 的可参数化核心（home 供测试注入临时目录）
async fn enrich_with_home(tools: &mut HashMap<String, CliTool>, home: &Path) {
    // 需要探测的适配器去重收集（HashMap 迭代序随机，顺序无关紧要）
    let mut kinds: Vec<AgentMetaKind> = Vec::new();
    for t in tools.values() {
        if t.agent_confidence.is_some()
            && let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref())
            && !kinds.contains(&kind)
        {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        return;
    }
    let home = home.to_path_buf(); // spawn_blocking 闭包要 'static
    let metas = tokio::task::spawn_blocking(move || {
        kinds
            .into_iter()
            .map(|k| (k, probe(k, &home)))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default(); // panic 时 fallback 无损：不写任何字段（None=未知）
    // 每轮直接覆盖（模块头注释）：探测值无条件写入，None 同样覆盖
    for t in tools.values_mut() {
        if t.agent_confidence.is_none() {
            continue;
        }
        let Some(kind) = agent::meta_kind(&t.name, t.package.as_deref()) else {
            continue;
        };
        if let Some((_, meta)) = metas.iter().find(|(k, _)| *k == kind) {
            t.login_state = meta.login_state;
            t.mcp_servers = meta.mcp_servers.clone();
        }
    }
}

/// 凭据文件存在 = Some(true)；缺失 = None（**不是 Some(false)**——凭据可能
/// 在 Keychain 等文件之外的位置，判未登录是撒谎）
fn file_exists(path: &Path) -> Option<bool> {
    std::fs::metadata(path).ok().map(|_| true)
}

/// 读 JSON 文件顶层 `mcpServers` 对象的键名（Claude Code / Gemini CLI 共用）。
/// None = 文件不存在/读不了/解析不了（未知）；`Some(vec![])` = 文件在但
/// 没有 `mcpServers` 键（读了配置、没有挂载）
fn json_mcp_names(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let names = value
        .get("mcpServers")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    Some(names)
}

/// Codex 登录态：auth.json 存在且为非空对象 → Some(true)；存在但空对象/
/// 非对象 → Some(false)（明确的登出态）；不存在/读不了/解析不了 → None
fn codex_login(path: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    Some(value.as_object().is_some_and(|m| !m.is_empty()))
}

/// 手写最小 TOML 小节头解析：逐行扫 `[mcp_servers.<name>]` 提取 `<name>`
/// （Codex 官方文档的 MCP 配置只有小节头形态）。局限见模块头：行内表/
/// 数组表不识别（`[[…]]` 双括号自然被裸 `[` 前缀匹配排除）；带引号的键名
/// 不认（server 名实际都是裸标识符）。`Some(vec![])` = 文件在但没有
/// mcp_servers 小节（没有挂载）
fn toml_mcp_names(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut names = Vec::new();
    for line in text.lines() {
        // 行内注释与小节名无关（裸键不含 #；TOML 里 # 起注释作用）
        let l = line.split('#').next().unwrap_or("").trim();
        let Some(inner) = l
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .map(str::trim)
        else {
            continue;
        };
        let Some(name) = inner.strip_prefix("mcp_servers.") else {
            continue;
        };
        // 子表（mcp_servers.x.y）与空名不算独立 server
        if !name.is_empty() && !name.contains('.') {
            names.push(name.to_string());
        }
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个用例独立的临时家目录（tag 区分并行用例）
    fn temp_home(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nt-agent-meta-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &std::path::PathBuf, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    /// Claude Code：凭据文件存在即已登录；mcpServers 键名入名单
    #[test]
    fn claude_code_probe() {
        let home = temp_home("claude");
        // 空家目录：全未知（凭据可能在 Keychain——不判未登录）
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.login_state, None);
        assert_eq!(meta.mcp_servers, None);

        // 登录 + 挂载（含 noterm 自举形态）
        write(&home.join(".claude/.credentials.json"), "{}");
        write(
            &home.join(".claude.json"),
            r#"{"other": 1, "mcpServers": {"noterm": {"command": "noterm"}, "exa": {}}}"#,
        );
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.login_state, Some(true));
        let mut names = meta.mcp_servers.clone().unwrap();
        names.sort();
        assert_eq!(names, vec!["exa".to_string(), "noterm".to_string()]);

        // 配置在但没有 mcpServers 键：诚实空态（读了配置、没有挂载）
        write(&home.join(".claude.json"), r#"{"other": 1}"#);
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Codex：auth.json 非空对象=已登录、空对象=登出、缺失=未知；TOML
    /// 小节头名单（行内表/数组表/注释不误收）
    #[test]
    fn codex_probe() {
        let home = temp_home("codex");
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.login_state, None, "auth.json 缺失 = 未知");
        assert_eq!(meta.mcp_servers, None);

        write(
            &home.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY": "sk-…"}"#,
        );
        write(
            &home.join(".codex/config.toml"),
            r#"
model = "gpt-5"
# [mcp_servers.commented_out]
[mcp_servers.noterm]
command = "noterm"

[mcp_servers.exa]
command = "exa-mcp"
# 行内表写法不覆盖（局限可接受）：mcp_servers.inline = { command = "x" }
[[mcp_servers.array_form]]
"#,
        );
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.login_state, Some(true));
        let mut names = meta.mcp_servers.clone().unwrap();
        names.sort();
        assert_eq!(names, vec!["exa".to_string(), "noterm".to_string()]);

        // 登出（空对象）+ 无 mcp_servers 小节（诚实空态）
        write(&home.join(".codex/auth.json"), "{}");
        write(&home.join(".codex/config.toml"), "model = \"gpt-5\"\n");
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.login_state, Some(false));
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 子表形态（mcp_servers.x.y）不算独立 server；非 mcp_servers 前缀的
    /// 小节（profile 等）不收
    #[test]
    fn codex_toml_ignores_subtables_and_other_sections() {
        let home = temp_home("codex-toml");
        write(
            &home.join(".codex/config.toml"),
            r#"
[profiles.default]
model = "o4-mini"

[mcp_servers.noterm.env]
KEY = "v"
"#,
        );
        let meta = probe(AgentMetaKind::Codex, &home);
        // mcp_servers.noterm.env 是子表：noterm 本体的小节头不在场 → 空名单
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Gemini CLI：oauth_creds.json 存在即已登录；settings.json 的
    /// mcpServers 键名
    #[test]
    fn gemini_probe() {
        let home = temp_home("gemini");
        let meta = probe(AgentMetaKind::GeminiCli, &home);
        assert_eq!(meta.login_state, None);
        assert_eq!(meta.mcp_servers, None);

        write(&home.join(".gemini/oauth_creds.json"), "{}");
        write(
            &home.join(".gemini/settings.json"),
            r#"{"theme": "dark", "mcpServers": {"noterm": {}}}"#,
        );
        let meta = probe(AgentMetaKind::GeminiCli, &home);
        assert_eq!(meta.login_state, Some(true));
        assert_eq!(meta.mcp_servers, Some(vec!["noterm".to_string()]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 坏档（解析不了的 JSON）= 未知 None，不猜
    #[test]
    fn unparseable_files_stay_unknown() {
        let home = temp_home("badjson");
        write(&home.join(".claude.json"), "{ not json");
        write(&home.join(".codex/config.toml"), ""); // 空文件：没有小节 → Some([])
        let meta = probe(AgentMetaKind::ClaudeCode, &home);
        assert_eq!(meta.mcp_servers, None, "解析失败不猜");
        let meta = probe(AgentMetaKind::Codex, &home);
        assert_eq!(meta.mcp_servers, Some(vec![]));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// enrich：仅识别为 Agent 的条目回填；同家适配器多条目共享结论；
    /// 未适配的 Agent（名录在册但无配置格式可探）与普通工具不触碰
    #[tokio::test]
    async fn enrich_fills_agent_entries_only() {
        use crate::cli::{AgentConfidence, Attribution, CliSource};
        let home = temp_home("enrich");
        write(
            &home.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY": "sk-…"}"#,
        );
        write(
            &home.join(".codex/config.toml"),
            // 尾随空格的小节头：trim 后入名单（P2 加固锁——空格入名单会打穿
            // noterm 自举的精确匹配）
            "[mcp_servers.noterm ]\ncommand = \"noterm\"\n[mcp_servers.gh]\n",
        );
        let mk =
            |key: &str, name: &str, package: Option<&str>, conf: Option<AgentConfidence>| CliTool {
                key: key.into(),
                name: name.into(),
                path: format!("/bin/{name}"),
                source: CliSource::Npm,
                package: package.map(str::to_string),
                bins: None,
                version: None,
                latest: None,
                checked_at_ms: None,
                repository: None,
                install_cmd: None,
                cask: false,
                installed_at_ms: None,
                agent_confidence: conf,
                file_size: None,
                code_signed: None,
                login_state: None,
                mcp_servers: None,
                description: None,
                license: None,
                version_history: None,
                used_by: None,
                attribution: Attribution::unknown(),
            };
        let mut tools = HashMap::from([
            // npm 形态的 Codex（名录命中 + 适配器命中）
            (
                "npm:@openai/codex:codex".to_string(),
                mk(
                    "npm:@openai/codex:codex",
                    "codex",
                    Some("@openai/codex"),
                    Some(AgentConfidence::Known),
                ),
            ),
            // 独立安装形态的 Codex（裸 bin；同一适配器共享结论）
            (
                "bin:codex:/x/.local/bin".to_string(),
                mk(
                    "bin:codex:/x/.local/bin",
                    "codex",
                    None,
                    Some(AgentConfidence::Known),
                ),
            ),
            // 名录在册但没有适配器的 Agent（kimi）：字段保持 None
            (
                "npm:@moonshot-ai/kimi-code:kimi".to_string(),
                mk(
                    "npm:@moonshot-ai/kimi-code:kimi",
                    "kimi",
                    Some("@moonshot-ai/kimi-code"),
                    Some(AgentConfidence::Known),
                ),
            ),
            // 普通工具（非 Agent）：不探
            (
                "npm:ripgrep:rg".to_string(),
                mk("npm:ripgrep:rg", "rg", Some("ripgrep"), None),
            ),
        ]);
        enrich_with_home(&mut tools, &home).await;
        let codex = &tools["npm:@openai/codex:codex"];
        assert_eq!(codex.login_state, Some(true));
        // noterm 带尾随空格（trim 加固）+ 第二台 server 一并入名单
        assert_eq!(
            codex.mcp_servers,
            Some(vec!["noterm".to_string(), "gh".to_string()])
        );
        let codex_bin = &tools["bin:codex:/x/.local/bin"];
        assert_eq!(codex_bin.login_state, Some(true), "同家适配器共享结论");
        let kimi = &tools["npm:@moonshot-ai/kimi-code:kimi"];
        assert_eq!(kimi.login_state, None, "名录在册但未适配：不猜");
        assert_eq!(kimi.mcp_servers, None);
        let rg = &tools["npm:ripgrep:rg"];
        assert_eq!(rg.login_state, None, "非 Agent 不探");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// 每轮直接覆盖语义的回填侧：已有旧值的条目被新探测结果无条件覆盖
    /// （登录态会变——保旧是撒谎；apply_scan 侧的合并语义另由 mod.rs 测试锁）
    #[tokio::test]
    async fn enrich_overwrites_stale_values() {
        use crate::cli::{AgentConfidence, Attribution, CliSource};
        let home = temp_home("enrich-overwrite");
        // 上一轮：已登录 + 挂载 noterm；这一轮：配置被清空（登出 + 无挂载）
        write(&home.join(".codex/auth.json"), "{}");
        write(&home.join(".codex/config.toml"), "\n");
        let stale = CliTool {
            login_state: Some(true),
            mcp_servers: Some(vec!["noterm".to_string()]),
            ..mk_codex()
        };
        let mut tools = HashMap::from([("npm:@openai/codex:codex".to_string(), stale)]);
        enrich_with_home(&mut tools, &home).await;
        let t = &tools["npm:@openai/codex:codex"];
        assert_eq!(t.login_state, Some(false), "登录态翻转直接覆盖");
        assert_eq!(t.mcp_servers, Some(vec![]), "挂载清空直接覆盖");
        let _ = std::fs::remove_dir_all(&home);

        fn mk_codex() -> CliTool {
            CliTool {
                key: "npm:@openai/codex:codex".into(),
                name: "codex".into(),
                path: "/bin/codex".into(),
                source: CliSource::Npm,
                package: Some("@openai/codex".into()),
                bins: None,
                version: None,
                latest: None,
                checked_at_ms: None,
                repository: None,
                install_cmd: None,
                cask: false,
                installed_at_ms: None,
                agent_confidence: Some(AgentConfidence::Known),
                file_size: None,
                code_signed: None,
                description: None,
                license: None,
                version_history: None,
                used_by: None,
                attribution: Attribution::unknown(),
                login_state: None,
                mcp_servers: None,
            }
        }
    }
}
