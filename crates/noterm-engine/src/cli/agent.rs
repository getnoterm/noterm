//! 编程 Agent 识别（Agents 模块 P0）：一个已安装的 CLI 工具是不是
//! "AI 编程 Agent"（Claude Code、Codex、Gemini CLI 这类）。
//!
//! 识别三级（可行性与 PRD 定案）：
//! 1. **内置已知名录**（高置信，`AgentConfidence::Known`）：产品维护的静态表，
//!    只收"安装这个包就是为了得到一个编程 Agent"的包；
//! 2. **依赖嗅探**（中置信，`AgentConfidence::Sniffed`）：npm 系包的
//!    package.json 里本来就写着依赖——dependencies/devDependencies 出现
//!    LLM SDK 本名即判为 Agent 载体。误报是接受的代价（一个只用
//!    openai SDK 做小功能的翻译 CLI 也会被嗅中），所以置信度低于名录；
//! 3. **人工标记**（终局，`AgentConfidence::Manual`）：cli-user.json 的
//!    `kind` 字段，快照合并时覆盖自动层、永不被扫描改写（对齐归因
//!    Manual 的只升不降语义）。
//!
//! 本模块只放纯函数（识别在扫描管线跑，单测见文件尾）；help 子命令启发式
//! 与登录态/权限/MCP 探测是 P1，不在本层。

use serde::{Deserialize, Serialize};

/// Agent 识别置信度（高 → 低：Manual > Known > Sniffed）。
/// `None` = 未识别为 Agent（或人工标记为普通工具）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConfidence {
    /// 人工标记（cli-user.json kind=agent；终局，不被扫描覆盖）
    Manual,
    /// 内置已知名录命中（高置信）
    Known,
    /// 包依赖嗅探命中 LLM SDK 本名（中置信，有误报）
    Sniffed,
}

/// 人工层条目类别（Agent 识别的人工兜底；缺省 None = 跟随自动识别）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliKind {
    Agent,
    Tool,
}

/// 内置已知 Agent 名录（高置信识别）。来源：NoTerm 产品维护的内置名录，
/// 非用户数据——收录标准是"这个包本身就是编程 Agent"，给 Agent 提供插件的
/// SDK/运行时不收。同时收录三种安装形态的身份 token：
/// 1. **npm 包名**（package，注册表键）；
/// 2. **brew formula/cask token**（brew 形态下 package-first 匹配用的是
///    formula token 而非 bin 名——token 不进名录就永远漏识别，2026-09-28
///    评审 P1-1；本机 brew 核实：gemini-cli/qwen-code 是 formula，
///    claude-code/cursor-cli 是 cask，codex/opencode 与 bin 名同名已覆盖；
///    2026-09-28 扩充核实的 crush/iflow-cli 均为第三方 tap 的 formula——
///    charmbracelet/tap/crush 与 iflow-ai/iflow-cli，token 与 bin 名或包名
///    对齐即可命中，tap 归属不参与匹配）；
/// 3. **独立安装形态的 bin 名**（curl|sh 落下的可执行文件名是唯一身份线索）。
pub(crate) const KNOWN_AGENT_IDENTS: &[&str] = &[
    "@openai/codex",             // Codex CLI（npm；bin: codex）
    "@anthropic-ai/claude-code", // Claude Code（npm；bin: claude）
    "@google/gemini-cli",        // Gemini CLI（npm；bin: gemini）
    "@qwen-code/qwen-code",      // Qwen Code（npm；bin: qwen）
    "@cursor/cli",               // Cursor CLI（npm；bin: cursor-agent）
    "claude-code",               // Claude Code（brew cask token；bin: claude）
    "gemini-cli",                // Gemini CLI（brew formula；bin: gemini）
    "qwen-code",                 // Qwen Code（brew formula；bin: qwen）
    "cursor-cli",                // Cursor CLI（brew cask token；bin: cursor-agent）
    "opencode-ai",               // opencode（npm 包名）
    "opencode",                  // opencode（独立安装 / brew formula 同名）
    "claude",                    // Claude Code 官方安装器落下的 bin 名（独立安装）
    "codex",                     // Codex 独立安装 / brew cask 同名
    "aider-chat",                // aider（PyPI / pipx）
    "github.com/block/goose",    // goose（go install 的 module path）
    "goose",                     // goose（独立安装 / brew 的 bin 名）
    // ---- 2026-09-28 扩充（8 → 21）：按 Agent 分组，包名/brew token/裸 bin 三形态对齐上方 ----
    "@github/copilot",        // GitHub Copilot CLI（GitHub；npm，bin: copilot）
    "copilot",                // GitHub Copilot CLI（独立安装的 bin 名）
    "@ampcode/cli",           // Amp（Sourcegraph；npm，bin: amp）
    "@sourcegraph/amp",       // Amp 旧包名（改名 @ampcode/cli 前的存量安装）
    "amp",                    // Amp（独立安装的 bin 名）
    "crush",                  // Crush（Charm；brew formula token＝bin 名，tap charmbracelet/tap）
    "@continuedev/cli",       // Continue CLI（continuedev；npm，bin: cn）
    "cn",                     // Continue CLI（独立安装的 bin 名）
    "openhands", // OpenHands（All-Hands-AI；PyPI 包名＝bin 名，pipx 经 main_package 命中）
    "hermes",    // Hermes Agent（Nous Research；curl 安装器的 bin 名）
    "@moonshot-ai/kimi-code", // Kimi Code（MoonshotAI；npm，bin: kimi）
    "kimi",      // Kimi Code（独立安装的 bin 名）
    "@iflow-ai/iflow-cli", // iFlow CLI（阿里心流 iflow-ai；npm，bin: iflow）
    "iflow-cli", // iFlow CLI（brew formula token，tap iflow-ai/iflow-cli）
    "iflow",     // iFlow CLI（独立安装的 bin 名）
    "@vegamo/deepcode-cli", // Deep Code（DeepSeek api-docs 官方指定集成；npm，bin: deepcode）
    "deepcode",  // Deep Code（独立安装的 bin 名）
    "trae-cli",  // TRAE Agent（字节 bytedance；uv tool 裸 bin，落在 ~/.local/bin）
    "zcode-cli", // ZCode CLI（智谱 GLM；npm 包名＝bin 名）
    "@earendil-works/pi-coding-agent", // Pi（Earendil Inc.；npm，bin: pi）
    "pi",        // Pi（独立安装的 bin 名）
    "dsh",       // DeepSeek Harness（deepseek-ai；源码安装的 bin 名。npm 的
                 // deepseek-harness 是官方预留占位包，官方包发布后升级为包名形态）
];

/// 名录命中：有包名时只认包名（注册表键天然精确，防止借名 bin 的
/// typosquat 混进 Known——`@evil/claude-code` 提供 `claude` 命令不算）；
/// 无包名（curl|sh 独立安装）时 bin 名是唯一身份线索，按名匹配。
pub fn is_known_agent(name: &str, package: Option<&str>) -> bool {
    match package {
        Some(p) => KNOWN_AGENT_IDENTS.contains(&p),
        None => KNOWN_AGENT_IDENTS.contains(&name),
    }
}

/// 依赖嗅探特征表（中置信）。只收 LLM SDK 本名（精确全等）。
/// **不收 MCP SDK**（@modelcontextprotocol/ 下任何包）：它同时是"构建
/// MCP server"的 SDK——chrome-devtools-mcp、mysql-mcp-server 这类纯 MCP
/// server 全靠它搭建，命中即误报（2026-09-28 真机裁决：前缀表与 SDK 本名
/// 一并移除；纯 MCP 型工具若真是 Agent，走人工标记 kind 终局）。
/// 也不收 "ai" 这类泛用名——误伤面太大。
const AGENT_SDK_EXACT: &[&str] = &[
    "openai",
    "anthropic",
    "claude-ai",
    "@anthropic-ai/sdk",
    "@google/genai",
    "@google/generative-ai",
];

/// package.json 的依赖嗅探：dependencies / devDependencies 任一命中特征表。
/// 依赖的 semver 值不参与判定。纯函数，输入是解析好的 package.json。
pub fn package_json_sniffed(pkg: &serde_json::Value) -> bool {
    ["dependencies", "devDependencies"]
        .iter()
        .any(|section| pkg[section].as_object().is_some_and(deps_sniffed))
}

fn deps_sniffed(deps: &serde_json::Map<String, serde_json::Value>) -> bool {
    deps.keys()
        .any(|name| AGENT_SDK_EXACT.contains(&name.as_str()))
}

/// Agent 识别（纯函数，扫描管线专用）：名录命中（Known）压过嗅探
/// （Sniffed）；`sniffed` 是**本轮是否读到了 package.json 及其结论**的三态
/// 信号——None（读不到/来源无此语义）不出 Sniffed，由快照合并层保旧；
/// Some(false)（读到且依赖干净）是干净的否定结论，允许旧 Sniffed 降级。
/// 人工层 kind 在快照合并时终局覆盖，不经过这里。
pub fn detect(name: &str, package: Option<&str>, sniffed: Option<bool>) -> Option<AgentConfidence> {
    if is_known_agent(name, package) {
        Some(AgentConfidence::Known)
    } else if sniffed == Some(true) {
        Some(AgentConfidence::Sniffed)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 识别矩阵：名录 / 嗅探 / 双命中取高 / 都不中
    #[test]
    fn detect_matrix() {
        // 名录命中（包名，scoped）
        assert_eq!(
            detect("claude", Some("@anthropic-ai/claude-code"), None),
            Some(AgentConfidence::Known)
        );
        // 名录命中（命令名，独立安装形态）
        assert_eq!(detect("opencode", None, None), Some(AgentConfidence::Known));
        assert_eq!(
            detect("goose", Some("github.com/block/goose"), None),
            Some(AgentConfidence::Known)
        );
        // 2026-09-28 扩充形态：scoped 包名（Kimi Code）、改名前的旧包名
        // （Amp）、PyPI/pipx 包名（OpenHands）
        assert_eq!(
            detect("kimi", Some("@moonshot-ai/kimi-code"), None),
            Some(AgentConfidence::Known)
        );
        assert_eq!(
            detect("amp", Some("@sourcegraph/amp"), None),
            Some(AgentConfidence::Known)
        );
        assert_eq!(
            detect("openhands", Some("openhands"), None),
            Some(AgentConfidence::Known)
        );
        // 2026-09-28 扩充形态：裸 bin（无包名的独立安装 / uv tool 落
        // ~/.local/bin 的 trae-cli 同理走这条）
        for bin in [
            "copilot",
            "amp",
            "cn",
            "hermes",
            "kimi",
            "iflow",
            "deepcode",
            "trae-cli",
            "zcode-cli",
            "pi",
            "dsh",
        ] {
            assert_eq!(detect(bin, None, None), Some(AgentConfidence::Known));
        }
        // 嗅探命中（中置信）
        assert_eq!(
            detect("my-runner", Some("my-runner"), Some(true)),
            Some(AgentConfidence::Sniffed)
        );
        // 读到且干净（Some(false)）：不是 Agent 的干净否定
        assert_eq!(detect("my-runner", Some("my-runner"), Some(false)), None);
        // 双命中取高：名录压过嗅探
        assert_eq!(
            detect("codex", Some("@openai/codex"), Some(true)),
            Some(AgentConfidence::Known)
        );
        // 都不中 → None
        assert_eq!(detect("ripgrep", Some("ripgrep"), None), None);
        // 名录大小写敏感：注册表键没有第二拼法，宽容匹配只会收进杂音
        assert_eq!(detect("Claude", None, None), None);
    }

    /// brew 形态的名录命中（2026-09-28 评审 P1-1）：package-first 匹配用的
    /// 是 formula/cask token（与 bin 名不同），token 不进名录就漏识别
    #[test]
    fn known_list_covers_brew_tokens() {
        // brew formula（本机 brew 核实）
        assert!(is_known_agent("gemini", Some("gemini-cli")));
        assert!(is_known_agent("qwen", Some("qwen-code")));
        // brew cask token（claude-code / cursor-cli 官方走 cask 分发）
        assert!(is_known_agent("claude", Some("claude-code")));
        assert!(is_known_agent("cursor-agent", Some("cursor-cli")));
        // 与 bin 名同名的 brew 形态（opencode formula / codex cask）
        assert!(is_known_agent("opencode", Some("opencode")));
        assert!(is_known_agent("codex", Some("codex")));
        // 第三方 tap 的 formula（2026-09-28 扩充核实：charmbracelet/tap/crush
        // 与 iflow-ai/iflow-cli；token 匹配不看 tap 归属）
        assert!(is_known_agent("crush", Some("crush")));
        assert!(is_known_agent("iflow", Some("iflow-cli")));
        // 端到端：brew 形态走 Known，且嗅探信号是干净否定也不影响名录结论
        assert_eq!(
            detect("claude", Some("claude-code"), Some(false)),
            Some(AgentConfidence::Known)
        );
        // token 相邻的撞名不误收
        assert!(!is_known_agent("claude", Some("claude-code-web")));
    }

    /// 名录边界：同名包但 scope 不同（@scope/claude-code）不算命中——
    /// 名录键是完整包名，scope 变了就是另一个包
    #[test]
    fn known_list_requires_exact_ident() {
        assert!(!is_known_agent("claude", Some("@evil/claude-code")));
        assert!(!is_known_agent("gemini", Some("gemini-cli-web")));
        assert!(is_known_agent("gemini", Some("@google/gemini-cli")));
    }

    /// 假包/占位包反例（2026-09-28 扩充锁定）：包名匹配是精确全等，
    /// 借名/占位/预留形态天然防——但要用测试锁住，防止名录演进时误收。
    #[test]
    fn known_list_rejects_fake_and_placeholder_packages() {
        // kimi-code（无 scope）：第三方 claude 代理包装（假包）；真身是
        // scoped 的 @moonshot-ai/kimi-code，命中、假包不命中
        assert!(!is_known_agent("kimi", Some("kimi-code")));
        assert!(is_known_agent("kimi", Some("@moonshot-ai/kimi-code")));
        // antigravity-cli：npm 占位伪包（Google Antigravity 不收录）
        assert!(!is_known_agent("antigravity", Some("antigravity-cli")));
        // plandex：npm 安全 holding 占位
        assert!(!is_known_agent("plandex", Some("plandex")));
        // deepseek-harness：官方预留占位（"Reserved package name... will be
        // published here when development completes"），官方包发布前不收；
        // DeepSeek Harness 的收录形态是裸 bin dsh
        assert!(!is_known_agent("dsh", Some("deepseek-harness")));
        assert!(is_known_agent("dsh", None));
    }

    #[test]
    fn known_list_covers_new_package_tokens() {
        // 新增包名形态逐个正向断言——裸 bin 断言用的是不同字符串，
        // 兜不住包名 token 的笔误（包形态命中会静默失效）
        let packages = [
            ("copilot", "@github/copilot"),
            ("amp", "@ampcode/cli"),
            ("cn", "@continuedev/cli"),
            ("iflow", "@iflow-ai/iflow-cli"),
            ("deepcode", "@vegamo/deepcode-cli"),
            ("pi", "@earendil-works/pi-coding-agent"),
        ];
        for (bin, pkg) in packages {
            assert!(is_known_agent(bin, Some(pkg)), "expected {pkg} in registry");
        }
    }

    /// 嗅探矩阵：dependencies / devDependencies / MCP SDK 反例 / 无关依赖
    #[test]
    fn package_json_sniff_matrix() {
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        // dependencies 命中
        assert!(package_json_sniffed(&json(
            r#"{"dependencies":{"openai":"^4.0.0","chalk":"^5.0.0"}}"#
        )));
        // devDependencies 命中（全局装的包在 install 阶段两类都会解析）
        assert!(package_json_sniffed(&json(
            r#"{"devDependencies":{"@anthropic-ai/sdk":"^0.39.0"}}"#
        )));
        // 2026-09-28 真机裁决反例：MCP SDK 是"构建 MCP server"的 SDK，
        // 不是 Agent 证据——chrome-devtools-mcp / mysql-mcp-server 这类
        // 纯 MCP server 只依赖它，命中即误报。SDK 本名与 server 变体、
        // 前缀族一律不认（原前缀表已删）
        assert!(!package_json_sniffed(&json(
            r#"{"dependencies":{"@modelcontextprotocol/sdk":"^1.0.0"}}"#
        )));
        assert!(!package_json_sniffed(&json(
            r#"{"dependencies":{"@modelcontextprotocol/server-filesystem":"^1.0.0"}}"#
        )));
        assert!(!package_json_sniffed(&json(
            r#"{"devDependencies":{"@modelcontextprotocol/sdk":"^1.0.0"}}"#
        )));
        // @google 双形态
        assert!(package_json_sniffed(&json(
            r#"{"dependencies":{"@google/generative-ai":"^0.24.0"}}"#
        )));
        assert!(package_json_sniffed(&json(
            r#"{"dependencies":{"@google/genai":"^1.0.0"}}"#
        )));
        // anthropic / claude-ai
        assert!(package_json_sniffed(&json(
            r#"{"dependencies":{"anthropic":"^0.39.0"}}"#
        )));
        assert!(package_json_sniffed(&json(
            r#"{"dependencies":{"claude-ai":"^1.0.0"}}"#
        )));
        // 无关依赖 / 无依赖段 / 依赖段非对象 → 不命中
        assert!(!package_json_sniffed(&json(
            r#"{"dependencies":{"chalk":"^5.0.0","commander":"^12.0.0"}}"#
        )));
        assert!(!package_json_sniffed(&json(
            r#"{"name":"x","version":"1.0.0"}"#
        )));
        assert!(!package_json_sniffed(&json(r#"{"dependencies":"bad"}"#)));
    }
}
