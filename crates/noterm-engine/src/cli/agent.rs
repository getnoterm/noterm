//! 编程 Agent 识别（Agents 模块 P0）：一个已安装的 CLI 工具是不是
//! "AI 编程 Agent"（Claude Code、Codex、Gemini CLI 这类）。
//!
//! 识别两级（2026-09-29 裁定，方案 A）：
//! 1. **内置已知名录**（`AgentConfidence::Known`）：产品维护的静态表，只收
//!    "安装这个包就是为了得到一个编程 Agent"的包；
//! 2. **人工标记**（终局，`AgentConfidence::Manual`）：cli-user.json 的
//!    `kind` 字段，快照合并时覆盖名录结论、永不被扫描改写（对齐归因
//!    Manual 的只升不降语义）。
//!
//! 依赖嗅探（原中置信 Sniffed：package.json 依赖出现 LLM SDK 即判 Agent）
//! 已按 2026-09-29 裁定整层删除——SDK 依赖作为信号的误报面不可收敛
//! （真机反例：impeccable 依赖 @anthropic-ai/sdk、chrome-devtools-mcp 依赖
//! @google/genai，都是普通工具）。存量缓存里的 Sniffed 条目靠合并层降级
//! 自愈，不需要迁移。
//!
//! 本模块只放纯函数（识别在扫描管线跑，单测见文件尾）；help 子命令启发式
//! 与登录态/权限/MCP 探测是 P1，不在本层。

use serde::{Deserialize, Serialize};

use super::agent_meta::AgentMetaKind;

/// Agent 识别置信度（高 → 低：Manual > Known）。
/// `None` = 未识别为 Agent（或人工标记为普通工具）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConfidence {
    /// 人工标记（cli-user.json kind=agent；终局，不被扫描覆盖）
    Manual,
    /// 内置已知名录命中（高置信）
    Known,
    /// **遗留 variant，仅为旧 cli-cache.json 反序列化兼容**——删掉会让旧档
    /// 解析炸掉。2026-09-29 起扫描管线不再产出它：存量条目在下一轮扫描
    /// 由 apply_scan 的降级逻辑清出（fresh None → 降级 None）。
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

/// Agent 识别（纯函数，扫描管线专用）：只认内置名录；人工层 kind 在快照
/// 合并时终局覆盖，不经过这里。
pub fn detect(name: &str, package: Option<&str>) -> Option<AgentConfidence> {
    is_known_agent(name, package).then_some(AgentConfidence::Known)
}

/// 名录条目 → 元数据探测适配器（P1 循环 A，探测实现见 `agent_meta` 模块）：
/// 主流三家有家目录配置可探（登录态 + MCP 挂载），其余名录成员返回 None
/// （不探、字段留 None）。匹配与识别同一身份语义（有包名认包名、无包名认
/// bin 名）——探测看的是**家目录配置文件**而非安装产物，同一家的一切安装
/// 形态（npm 包名 / brew token / curl|sh 落下的裸 bin，如 claude）共用同
/// 一个适配器。
pub(crate) fn meta_kind(name: &str, package: Option<&str>) -> Option<AgentMetaKind> {
    let ident = package.unwrap_or(name);
    match ident {
        // Claude Code：npm @anthropic-ai/claude-code / brew cask token
        // claude-code / 独立安装的裸 bin claude
        "@anthropic-ai/claude-code" | "claude-code" | "claude" => Some(AgentMetaKind::ClaudeCode),
        // Codex：npm @openai/codex / 独立安装或 brew 的 codex
        "@openai/codex" | "codex" => Some(AgentMetaKind::Codex),
        // Gemini CLI：npm @google/gemini-cli / brew formula token gemini-cli
        "@google/gemini-cli" | "gemini-cli" => Some(AgentMetaKind::GeminiCli),
        _ => None,
    }
}

/// 名录成员的官方仓库（2026-10-05 opencode 事故催生：standalone 安装的
/// Agent 连"去哪查版本"都无处可查，用户被迫手填仓库地址）。只收**经
/// 机器核实**的地址（npm registry 元数据 / PyPI / gh 逐一验证过，2026-10-05
/// 批量核验）；私有或核不实的成员返回 None——宁缺毋滥，错的仓库比没有
/// 更糟（版本检查会一直空转在「未检查」）。写进自动层 `repository`
/// （人工层 repo_url 仍终局覆盖），有包语义的成员注册表通道优先、此值
/// 仅作展示与兜底。
pub(crate) fn known_repo(name: &str, package: Option<&str>) -> Option<&'static str> {
    let ident = package.unwrap_or(name);
    match ident {
        // Codex：npm 元数据
        "@openai/codex" | "codex" => Some("https://github.com/openai/codex"),
        // Gemini CLI：npm 元数据
        "@google/gemini-cli" | "gemini-cli" => Some("https://github.com/google-gemini/gemini-cli"),
        // Qwen Code：npm 元数据
        "@qwen-code/qwen-code" | "qwen-code" => Some("https://github.com/QwenLM/qwen-code"),
        // opencode：官方已从 sst 迁移改名（gh 验证 301 → anomalyco）
        "opencode-ai" | "opencode" => Some("https://github.com/anomalyco/opencode"),
        // aider：PyPI Homepage
        "aider-chat" => Some("https://github.com/Aider-AI/aider"),
        // goose：go install 的 module path 即仓库（名录 ident 本身）
        "github.com/block/goose" | "goose" => Some("https://github.com/block/goose"),
        // GitHub Copilot CLI：npm 元数据
        "@github/copilot" | "copilot" => Some("https://github.com/github/copilot-cli"),
        // Amp 旧包名（现包 @ampcode/cli 未声明仓库；闭源，只收旧名的）
        "@sourcegraph/amp" => Some("https://github.com/sourcegraph/amp"),
        // Continue CLI：npm 元数据
        "@continuedev/cli" | "cn" => Some("https://github.com/continuedev/continue"),
        // OpenHands：组织已改名（gh 验证 All-Hands-AI → OpenHands）
        "openhands" => Some("https://github.com/OpenHands/OpenHands"),
        // Crush：brew tap（charmbracelet/tap）对应的仓库
        "crush" => Some("https://github.com/charmbracelet/crush"),
        // Kimi Code：npm 元数据
        "@moonshot-ai/kimi-code" | "kimi" => Some("https://github.com/MoonshotAI/kimi-code"),
        // iFlow CLI：npm 元数据（与 brew tap 同名对齐）
        "@iflow-ai/iflow-cli" | "iflow-cli" | "iflow" => {
            Some("https://github.com/iflow-ai/iflow-cli")
        }
        // Deep Code：npm 元数据
        "@vegamo/deepcode-cli" | "deepcode" => Some("https://github.com/lessweb/deepcode-cli"),
        // TRAE Agent：bin 名与仓库名不同（gh 验证）
        "trae-cli" => Some("https://github.com/bytedance/trae-agent"),
        // Pi：npm 元数据（仓库短名 pi）
        "@earendil-works/pi-coding-agent" | "pi" => Some("https://github.com/earendil-works/pi"),
        // 未收录（私有/无法核实，2026-10-05 核验空白）：claude-code（仓库
        // 私有 404）、@cursor/cli、@ampcode/cli、zcode-cli、hermes、dsh
        _ => None,
    }
}

/// 名录成员的官方 npm 包身份（2026-10-13 GitHub 降级裁定）：安装形态是
/// brew/curl|sh 时本地没有包语义，但**发布流水线先过 npm**——registry 元数据
/// 就是权威版本源，匿名可查、不受 GitHub API 限流（Magpie 逆向的同款认知：
/// "官方仓库在 GitHub" ≠ "版本信息只在 GitHub"）。version_source 据此让
/// standalone 安装的 Agent 查新走 NpmRegistry，`repository` 退为展示与兜底。
/// 只收**当前仍在 npm 发版**的包：改名遗留（@sourcegraph/amp，已迁
/// @ampcode/cli）不收——冻结的旧包会永远报"已是最新"；非 npm 分发的成员
/// （aider PyPI / goose go install / openhands PyPI / crush brew / trae-cli
/// uv / hermes curl / dsh 占位包）不收，走 GitRepo 兜底。
pub(crate) fn known_npm_package(name: &str, package: Option<&str>) -> Option<&'static str> {
    let ident = package.unwrap_or(name);
    match ident {
        "@openai/codex" | "codex" => Some("@openai/codex"),
        "@anthropic-ai/claude-code" | "claude-code" | "claude" => Some("@anthropic-ai/claude-code"),
        "@google/gemini-cli" | "gemini-cli" => Some("@google/gemini-cli"),
        "@qwen-code/qwen-code" | "qwen-code" => Some("@qwen-code/qwen-code"),
        "@cursor/cli" => Some("@cursor/cli"),
        "opencode-ai" | "opencode" => Some("opencode-ai"),
        "@github/copilot" | "copilot" => Some("@github/copilot"),
        "@ampcode/cli" | "amp" => Some("@ampcode/cli"),
        "@continuedev/cli" | "cn" => Some("@continuedev/cli"),
        "@moonshot-ai/kimi-code" | "kimi" => Some("@moonshot-ai/kimi-code"),
        "@iflow-ai/iflow-cli" | "iflow-cli" | "iflow" => Some("@iflow-ai/iflow-cli"),
        "@vegamo/deepcode-cli" | "deepcode" => Some("@vegamo/deepcode-cli"),
        "zcode-cli" => Some("zcode-cli"),
        "@earendil-works/pi-coding-agent" | "pi" => Some("@earendil-works/pi-coding-agent"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// npm 身份映射矩阵：三形态同指一个包；改名遗留与 npm 之外的分发
    /// 不收（冻结旧包永远报"已是最新"是比无源更糟的谎话）
    #[test]
    fn known_npm_package_matrix() {
        for (name, package, expect) in [
            ("codex", Some("@openai/codex"), Some("@openai/codex")),
            ("codex", None, Some("@openai/codex")),
            ("claude", None, Some("@anthropic-ai/claude-code")),
            (
                "claude",
                Some("claude-code"),
                Some("@anthropic-ai/claude-code"),
            ),
            ("opencode", None, Some("opencode-ai")),
            ("kimi", None, Some("@moonshot-ai/kimi-code")),
            ("iflow", None, Some("@iflow-ai/iflow-cli")),
            ("zcode-cli", None, Some("zcode-cli")),
        ] {
            assert_eq!(known_npm_package(name, package), expect, "{name}");
        }
        // 不收：go/PyPI/uv/curl 分发、改名遗留
        for name in [
            "goose",
            "aider-chat",
            "openhands",
            "trae-cli",
            "hermes",
            "dsh",
            "crush",
        ] {
            assert_eq!(known_npm_package(name, None), None, "{name}");
        }
        assert_eq!(known_npm_package("amp", Some("@sourcegraph/amp")), None);
        // 名录外不猜
        assert_eq!(known_npm_package("ripgrep", None), None);
    }

    /// 识别矩阵：名录命中与否（识别只此一个自动信号——依赖嗅探已按
    /// 2026-09-29 裁定删除，反例 impeccable/chrome-devtools-mcp）
    #[test]
    fn detect_matrix() {
        // 名录命中（包名，scoped）
        assert_eq!(
            detect("claude", Some("@anthropic-ai/claude-code")),
            Some(AgentConfidence::Known)
        );
        // 名录命中（命令名，独立安装形态）
        assert_eq!(detect("opencode", None), Some(AgentConfidence::Known));
        assert_eq!(
            detect("goose", Some("github.com/block/goose")),
            Some(AgentConfidence::Known)
        );
        // 2026-09-28 扩充形态：scoped 包名（Kimi Code）、改名前的旧包名
        // （Amp）、PyPI/pipx 包名（OpenHands）
        assert_eq!(
            detect("kimi", Some("@moonshot-ai/kimi-code")),
            Some(AgentConfidence::Known)
        );
        assert_eq!(
            detect("amp", Some("@sourcegraph/amp")),
            Some(AgentConfidence::Known)
        );
        assert_eq!(
            detect("openhands", Some("openhands")),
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
            assert_eq!(detect(bin, None), Some(AgentConfidence::Known));
        }
        // 都不中 → None（依赖 LLM SDK 不再是 Agent 证据）
        assert_eq!(detect("ripgrep", Some("ripgrep")), None);
        assert_eq!(detect("impeccable", Some("impeccable")), None);
        // 名录大小写敏感：注册表键没有第二拼法，宽容匹配只会收进杂音
        assert_eq!(detect("Claude", None), None);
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

    /// 遗留 Sniffed variant 的反序列化兼容（2026-09-29 裁定）：旧缓存里的
    /// "sniffed" 字符串必须还能解析（删 variant 会炸旧档），但代码不再产出
    #[test]
    fn legacy_sniffed_variant_still_deserializes() {
        let c: AgentConfidence = serde_json::from_str(r#""sniffed""#).unwrap();
        assert_eq!(c, AgentConfidence::Sniffed);
    }

    /// 名录 → 元数据适配器映射矩阵：三家的全部身份形态（npm 包名 / brew
    /// token / 裸 bin）各自归位；未适配的名录成员（kimi 等）与名录外工具
    /// 返回 None。匹配语义与识别同构：有包名认包名
    #[test]
    fn meta_kind_maps_ident_forms_to_adapters() {
        use crate::cli::agent_meta::AgentMetaKind as K;
        // Claude Code 三形态
        assert_eq!(
            meta_kind("claude", Some("@anthropic-ai/claude-code")),
            Some(K::ClaudeCode)
        );
        assert_eq!(
            meta_kind("claude", Some("claude-code")),
            Some(K::ClaudeCode)
        );
        assert_eq!(meta_kind("claude", None), Some(K::ClaudeCode));
        // Codex 两形态
        assert_eq!(meta_kind("codex", Some("@openai/codex")), Some(K::Codex));
        assert_eq!(meta_kind("codex", None), Some(K::Codex));
        // Gemini CLI 两形态（裸 bin gemini 不在名录，识别层已挡在前面）
        assert_eq!(
            meta_kind("gemini", Some("@google/gemini-cli")),
            Some(K::GeminiCli)
        );
        assert_eq!(meta_kind("gemini", Some("gemini-cli")), Some(K::GeminiCli));
        // 名录在册但无适配器：不探
        assert_eq!(meta_kind("kimi", Some("@moonshot-ai/kimi-code")), None);
        assert_eq!(meta_kind("dsh", None), None);
        // 名录外：不探
        assert_eq!(meta_kind("ripgrep", Some("ripgrep")), None);
        // 有包名时认包名（与识别同构——借名/撞名 bin 不映射）
        assert_eq!(meta_kind("claude", Some("@evil/claude-code")), None);
    }

    /// 名录仓库元数据矩阵（2026-10-05）：三形态 ident 与识别同构对齐；
    /// 私有/未核实成员（宁缺毋滥）与名录外都返回 None
    #[test]
    fn known_repo_matrix() {
        // npm 包名形态与独立安装 bin 形态同指一个仓库
        assert_eq!(
            known_repo("codex", Some("@openai/codex")),
            Some("https://github.com/openai/codex")
        );
        assert_eq!(
            known_repo("codex", None),
            Some("https://github.com/openai/codex")
        );
        // opencode：迁移后的新组织名（2026-10-05 gh 验证）
        assert_eq!(
            known_repo("opencode", Some("opencode-ai")),
            Some("https://github.com/anomalyco/opencode")
        );
        // 三 ident 一组（iFlow）
        for ident in ["@iflow-ai/iflow-cli", "iflow-cli", "iflow"] {
            assert_eq!(
                known_repo(ident, None),
                Some("https://github.com/iflow-ai/iflow-cli")
            );
        }
        // 名录在册但仓库未核实（claude-code 私有 404）：不出地址
        assert_eq!(
            known_repo("claude", Some("@anthropic-ai/claude-code")),
            None
        );
        // 名录外：None
        assert_eq!(known_repo("gh", Some("gh")), None);
        // 有包名时认包名（与识别同构——借名 bin 不带出别人的仓库）
        assert_eq!(known_repo("opencode", Some("@evil/pkg")), None);
    }
}
