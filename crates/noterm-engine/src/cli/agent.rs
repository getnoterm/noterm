//! Coding-agent identification (Agents module P0): whether an installed
//! CLI tool is an "AI coding agent" (Claude Code, Codex, Gemini CLI and
//! the like).
//!
//! Two identification tiers (scheme A):
//! 1. **Built-in known list** (`AgentConfidence::Known`): a static table
//!    maintained by the product, admitting only packages "installed for
//!    the purpose of getting a coding agent";
//! 2. **Manual marking** (final, `AgentConfidence::Manual`): the `kind`
//!    field in cli-user.json; overrides the list's conclusion at snapshot
//!    merge and is never rewritten by scans (aligned with attribution's
//!    Manual only-up semantics).
//!
//! Dependency sniffing (the former medium-confidence Sniffed: an LLM SDK
//! in package.json dependencies implied Agent) has been deleted as a
//! whole layer — the false-positive surface of SDK dependencies as a
//! signal cannot be contained (real-machine counterexamples: impeccable
//! depends on @anthropic-ai/sdk, chrome-devtools-mcp on @google/genai —
//! both ordinary tools). Legacy Sniffed entries in existing caches heal
//! themselves via downgrade at the merge layer; no migration needed.
//!
//! This module holds pure functions only (identification runs in the scan
//! pipeline, unit tests at the end of the file); help-subcommand
//! heuristics and login-state/permission/MCP probing are planned for a
//! later phase, not in this layer.

use serde::{Deserialize, Serialize};

use super::agent_meta::AgentMetaKind;

/// Agent-identification confidence (high → low: Manual > Known).
/// `None` = not identified as an Agent (or manually marked as an ordinary
/// tool).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentConfidence {
    /// Manual marking (cli-user.json kind=agent; final, never overwritten
    /// by scans)
    Manual,
    /// Hit in the built-in known list (high confidence)
    Known,
    /// **Legacy variant, kept only for deserializing old cli-cache.json**
    /// — removing it would break old archives. The scan pipeline no
    /// longer produces it: existing entries are cleared by apply_scan's
    /// downgrade logic on the next scan (fresh None → downgraded None).
    Sniffed,
}

/// Manual-layer entry kind (the manual fallback for Agent identification;
/// default None = follow automatic detection)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliKind {
    Agent,
    Tool,
}

/// Built-in known-agent list (high-confidence identification). Source:
/// NoTerm's product-maintained built-in list, not user data — admission
/// criterion is "this package itself is a coding agent"; SDKs/runtimes
/// that merely provide plugins for agents are not admitted. Identity
/// tokens for all three install shapes are included:
/// 1. **npm package name** (package, the registry key);
/// 2. **brew formula/cask token** (in the brew shape, package-first
///    matching uses the formula token, not the bin name — a token absent
///    from the list would forever miss identification. Verified against
///    local brew: gemini-cli/qwen-code are formulas, claude-code/
///    cursor-cli are casks, codex/opencode share their bin names and were
///    already covered; crush/iflow-cli, verified on addition, are
///    third-party-tap formulas — charmbracelet/tap/crush and
///    iflow-ai/iflow-cli — where aligning the token with the bin name or
///    package name is enough for a hit, tap ownership takes no part in
///    matching);
/// 3. **bin name for standalone installs** (the executable name dropped
///    by curl|sh is the only identity clue).
pub(crate) const KNOWN_AGENT_IDENTS: &[&str] = &[
    "@openai/codex",             // Codex CLI (npm; bin: codex)
    "@anthropic-ai/claude-code", // Claude Code (npm; bin: claude)
    "@google/gemini-cli",        // Gemini CLI (npm; bin: gemini)
    "@qwen-code/qwen-code",      // Qwen Code (npm; bin: qwen)
    "@cursor/cli",               // Cursor CLI (npm; bin: cursor-agent)
    "claude-code",               // Claude Code (brew cask token; bin: claude)
    "gemini-cli",                // Gemini CLI (brew formula; bin: gemini)
    "qwen-code",                 // Qwen Code (brew formula; bin: qwen)
    "cursor-cli",                // Cursor CLI (brew cask token; bin: cursor-agent)
    "opencode-ai",               // opencode (npm package name)
    "opencode",                  // opencode (standalone install / same-named brew formula)
    "claude",     // bin name dropped by Claude Code's official installer (standalone)
    "codex",      // Codex standalone install / same-named brew cask
    "aider-chat", // aider (PyPI / pipx)
    "github.com/block/goose", // goose (go install module path)
    "goose",      // goose (standalone install / brew bin name)
    // ---- Extension: grouped by agent, package/brew-token/bare-bin shapes aligned with the above ----
    "@github/copilot",        // GitHub Copilot CLI (GitHub; npm, bin: copilot)
    "copilot",                // GitHub Copilot CLI (standalone-install bin name)
    "@ampcode/cli",           // Amp (Sourcegraph; npm, bin: amp)
    "@sourcegraph/amp", // Amp's old package name (installs predating the rename to @ampcode/cli)
    "amp",              // Amp (standalone-install bin name)
    "crush",            // Crush (Charm; brew formula token = bin name, tap charmbracelet/tap)
    "@continuedev/cli", // Continue CLI (continuedev; npm, bin: cn)
    "cn",               // Continue CLI (standalone-install bin name)
    "openhands", // OpenHands (All-Hands-AI; PyPI package name = bin name, pipx hits via main_package)
    "hermes",    // Hermes Agent (Nous Research; curl-installer bin name)
    "@moonshot-ai/kimi-code", // Kimi Code (MoonshotAI; npm, bin: kimi)
    "kimi",      // Kimi Code (standalone-install bin name)
    "@iflow-ai/iflow-cli", // iFlow CLI (iflow-ai; npm, bin: iflow)
    "iflow-cli", // iFlow CLI (brew formula token, tap iflow-ai/iflow-cli)
    "iflow",     // iFlow CLI (standalone-install bin name)
    "@vegamo/deepcode-cli", // Deep Code (integration designated by DeepSeek api-docs; npm, bin: deepcode)
    "deepcode",             // Deep Code (standalone-install bin name)
    "trae-cli",             // TRAE Agent (bytedance; uv tool bare bin, lands in ~/.local/bin)
    "zcode-cli",            // ZCode CLI (Zhipu GLM; npm package name = bin name)
    "@earendil-works/pi-coding-agent", // Pi (Earendil Inc.; npm, bin: pi)
    "pi",                   // Pi (standalone-install bin name)
    "dsh",                  // DeepSeek Harness (deepseek-ai; source-install bin name. npm's
                            // deepseek-harness is the officially reserved placeholder package;
                            // upgrade to the package-name shape once the official package ships)
];

/// List hit: with a package name, only the package name counts (registry
/// keys are exact by nature, keeping name-borrowing typosquats out of
/// Known — `@evil/claude-code` providing the `claude` command doesn't
/// count); without a package name (curl|sh standalone install) the bin
/// name is the only identity clue, matched by name.
pub fn is_known_agent(name: &str, package: Option<&str>) -> bool {
    match package {
        Some(p) => KNOWN_AGENT_IDENTS.contains(&p),
        None => KNOWN_AGENT_IDENTS.contains(&name),
    }
}

/// Agent identification (pure function, scan-pipeline only): the built-in
/// list only; the manual-layer kind overrides finally at snapshot merge,
/// never passing through here.
pub fn detect(name: &str, package: Option<&str>) -> Option<AgentConfidence> {
    is_known_agent(name, package).then_some(AgentConfidence::Known)
}

/// List entry → metadata-probe adapter (probe implementations live in
/// the `agent_meta` module): the big three have home-directory configs
/// worth probing (login state + MCP mounts); the other list members
/// return None (no probe, fields stay None). Matching shares the same
/// identity semantics as identification (package name when present, bin
/// name otherwise) — the probe looks at the **home-directory config
/// files**, not install artifacts, so every install shape of the same
/// agent (npm package / brew token / bare curl|sh bin, e.g. claude)
/// shares one adapter.
pub(crate) fn meta_kind(name: &str, package: Option<&str>) -> Option<AgentMetaKind> {
    let ident = package.unwrap_or(name);
    match ident {
        // Claude Code: npm @anthropic-ai/claude-code / brew cask token
        // claude-code / standalone bare bin claude
        "@anthropic-ai/claude-code" | "claude-code" | "claude" => Some(AgentMetaKind::ClaudeCode),
        // Codex: npm @openai/codex / standalone or brew codex
        "@openai/codex" | "codex" => Some(AgentMetaKind::Codex),
        // Gemini CLI: npm @google/gemini-cli / brew formula token gemini-cli
        "@google/gemini-cli" | "gemini-cli" => Some(AgentMetaKind::GeminiCli),
        _ => None,
    }
}

/// Official repositories of list members (born from the opencode
/// incident: a standalone-installed agent had nowhere to "look up the
/// version", forcing users to hand-enter the repository URL). Only
/// **machine-verified** addresses are admitted (each verified against
/// npm registry metadata / PyPI / gh); private or unverifiable members
/// return None — better missing than wrong (a wrong repository keeps the
/// version check spinning on "not checked" forever). Written into the
/// automatic layer's `repository` (the manual layer's repo_url still
/// overrides finally); for members with package semantics the registry
/// channel takes priority, and this value is display/fallback only.
pub(crate) fn known_repo(name: &str, package: Option<&str>) -> Option<&'static str> {
    let ident = package.unwrap_or(name);
    match ident {
        // Codex: npm metadata
        "@openai/codex" | "codex" => Some("https://github.com/openai/codex"),
        // Gemini CLI: npm metadata
        "@google/gemini-cli" | "gemini-cli" => Some("https://github.com/google-gemini/gemini-cli"),
        // Qwen Code: npm metadata
        "@qwen-code/qwen-code" | "qwen-code" => Some("https://github.com/QwenLM/qwen-code"),
        // opencode: officially migrated and renamed away from sst
        // (gh verifies 301 → anomalyco)
        "opencode-ai" | "opencode" => Some("https://github.com/anomalyco/opencode"),
        // aider: PyPI Homepage
        "aider-chat" => Some("https://github.com/Aider-AI/aider"),
        // goose: the go install module path is the repository
        // (the list ident itself)
        "github.com/block/goose" | "goose" => Some("https://github.com/block/goose"),
        // GitHub Copilot CLI: npm metadata
        "@github/copilot" | "copilot" => Some("https://github.com/github/copilot-cli"),
        // Amp's old package name (the current @ampcode/cli declares no
        // repository; closed source, only the old name's is kept)
        "@sourcegraph/amp" => Some("https://github.com/sourcegraph/amp"),
        // Continue CLI: npm metadata
        "@continuedev/cli" | "cn" => Some("https://github.com/continuedev/continue"),
        // OpenHands: the organization was renamed
        // (gh verifies All-Hands-AI → OpenHands)
        "openhands" => Some("https://github.com/OpenHands/OpenHands"),
        // Crush: repository behind the brew tap (charmbracelet/tap)
        "crush" => Some("https://github.com/charmbracelet/crush"),
        // Kimi Code: npm metadata
        "@moonshot-ai/kimi-code" | "kimi" => Some("https://github.com/MoonshotAI/kimi-code"),
        // iFlow CLI: npm metadata (aligned with the same-named brew tap)
        "@iflow-ai/iflow-cli" | "iflow-cli" | "iflow" => {
            Some("https://github.com/iflow-ai/iflow-cli")
        }
        // Deep Code: npm metadata
        "@vegamo/deepcode-cli" | "deepcode" => Some("https://github.com/lessweb/deepcode-cli"),
        // TRAE Agent: bin name differs from the repository name
        // (gh-verified)
        "trae-cli" => Some("https://github.com/bytedance/trae-agent"),
        // Pi: npm metadata (short repository name pi)
        "@earendil-works/pi-coding-agent" | "pi" => Some("https://github.com/earendil-works/pi"),
        // Not admitted (private / unverifiable): claude-code (repository
        // 404s as private), @cursor/cli, @ampcode/cli, zcode-cli, hermes,
        // dsh
        _ => None,
    }
}

/// Official npm package identity of list members: when the install shape
/// is brew/curl|sh there is no local package semantics, but the
/// **release pipeline goes through npm first** — registry metadata is
/// the authoritative version source, queryable anonymously and untouched
/// by GitHub API rate limits ("the official repository is on GitHub" ≠
/// "version info lives only on GitHub"). version_source uses this so
/// standalone-installed agents check for updates via NpmRegistry, and
/// `repository` steps back to display/fallback. Only packages **still
/// publishing on npm** are admitted: rename leftovers (@sourcegraph/amp,
/// moved to @ampcode/cli) are not — a frozen old package would forever
/// report "up to date"; members not distributed via npm (aider PyPI /
/// goose go install / openhands PyPI / crush brew / trae-cli uv /
/// hermes curl / dsh placeholder package) are not admitted and fall back
/// to GitRepo.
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

    /// npm identity mapping matrix: all three shapes point to one package;
    /// rename leftovers and non-npm distribution are not admitted (a
    /// frozen old package forever reporting "up to date" is a worse lie
    /// than having no source)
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
        // Not admitted: go/PyPI/uv/curl distribution, rename leftovers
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
        // No guessing outside the list
        assert_eq!(known_npm_package("ripgrep", None), None);
    }

    /// Identification matrix: list hit or not (the one automatic signal —
    /// dependency sniffing was deleted; counterexamples
    /// impeccable/chrome-devtools-mcp)
    #[test]
    fn detect_matrix() {
        // List hit (package name, scoped)
        assert_eq!(
            detect("claude", Some("@anthropic-ai/claude-code")),
            Some(AgentConfidence::Known)
        );
        // List hit (command name, standalone install shape)
        assert_eq!(detect("opencode", None), Some(AgentConfidence::Known));
        assert_eq!(
            detect("goose", Some("github.com/block/goose")),
            Some(AgentConfidence::Known)
        );
        // Extended shapes: scoped package names (Kimi Code), pre-rename
        // old package names (Amp), PyPI/pipx package names (OpenHands)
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
        // Extended shapes: bare bins (standalone installs without a
        // package name; trae-cli dropped into ~/.local/bin by uv tool goes
        // through the same path)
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
        // No hit → None (an LLM SDK dependency is no longer agent
        // evidence)
        assert_eq!(detect("ripgrep", Some("ripgrep")), None);
        assert_eq!(detect("impeccable", Some("impeccable")), None);
        // The list is case-sensitive: registry keys have no second
        // spelling; lenient matching only admits noise
        assert_eq!(detect("Claude", None), None);
    }

    /// List hits in the brew shape: package-first matching uses the
    /// formula/cask token (different from the bin name); a token missing
    /// from the list means missed identification
    #[test]
    fn known_list_covers_brew_tokens() {
        // brew formulas (verified against local brew)
        assert!(is_known_agent("gemini", Some("gemini-cli")));
        assert!(is_known_agent("qwen", Some("qwen-code")));
        // brew cask tokens (claude-code / cursor-cli officially
        // distribute via cask)
        assert!(is_known_agent("claude", Some("claude-code")));
        assert!(is_known_agent("cursor-agent", Some("cursor-cli")));
        // brew shapes sharing the bin name (opencode formula / codex
        // cask)
        assert!(is_known_agent("opencode", Some("opencode")));
        assert!(is_known_agent("codex", Some("codex")));
        // Third-party-tap formulas (charmbracelet/tap/crush and
        // iflow-ai/iflow-cli; token matching ignores tap ownership)
        assert!(is_known_agent("crush", Some("crush")));
        assert!(is_known_agent("iflow", Some("iflow-cli")));
        // Names adjacent to a token are not admitted by mistake
        assert!(!is_known_agent("claude", Some("claude-code-web")));
    }

    /// List boundary: a same-named package under a different scope
    /// (@scope/claude-code) is not a hit — list keys are full package
    /// names; a different scope is a different package
    #[test]
    fn known_list_requires_exact_ident() {
        assert!(!is_known_agent("claude", Some("@evil/claude-code")));
        assert!(!is_known_agent("gemini", Some("gemini-cli-web")));
        assert!(is_known_agent("gemini", Some("@google/gemini-cli")));
    }

    /// Fake/placeholder package counterexamples: package-name matching is
    /// exact equality, so name-borrowing/placeholder/reserved shapes are
    /// naturally defended — but tests must lock it down so list evolution
    /// doesn't admit them by accident.
    #[test]
    fn known_list_rejects_fake_and_placeholder_packages() {
        // kimi-code (no scope): a third-party claude proxy wrapper (fake
        // package); the real one is the scoped @moonshot-ai/kimi-code —
        // that hits, the fake doesn't
        assert!(!is_known_agent("kimi", Some("kimi-code")));
        assert!(is_known_agent("kimi", Some("@moonshot-ai/kimi-code")));
        // antigravity-cli: npm placeholder fake package (Google
        // Antigravity not admitted)
        assert!(!is_known_agent("antigravity", Some("antigravity-cli")));
        // plandex: npm security-holding placeholder
        assert!(!is_known_agent("plandex", Some("plandex")));
        // deepseek-harness: officially reserved placeholder ("Reserved
        // package name... will be published here when development
        // completes") — not admitted until the official package ships;
        // DeepSeek Harness's admitted shape is the bare bin dsh
        assert!(!is_known_agent("dsh", Some("deepseek-harness")));
        assert!(is_known_agent("dsh", None));
    }

    #[test]
    fn known_list_covers_new_package_tokens() {
        // Positive assertions for each added package-name shape —
        // bare-bin assertions use different strings and can't catch typos
        // in package tokens (package-shape hits would fail silently)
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

    /// Deserialization compatibility for the legacy Sniffed variant:
    /// "sniffed" strings in old caches must still parse (deleting the
    /// variant would break old archives), but the code no longer produces
    /// it
    #[test]
    fn legacy_sniffed_variant_still_deserializes() {
        let c: AgentConfidence = serde_json::from_str(r#""sniffed""#).unwrap();
        assert_eq!(c, AgentConfidence::Sniffed);
    }

    /// List → metadata-adapter mapping matrix: every identity shape of
    /// the big three (npm package / brew token / bare bin) maps to its
    /// adapter; unadapted list members (kimi etc.) and non-list tools
    /// return None. Matching semantics mirror identification: package
    /// name when present
    #[test]
    fn meta_kind_maps_ident_forms_to_adapters() {
        use crate::cli::agent_meta::AgentMetaKind as K;
        // Claude Code's three shapes
        assert_eq!(
            meta_kind("claude", Some("@anthropic-ai/claude-code")),
            Some(K::ClaudeCode)
        );
        assert_eq!(
            meta_kind("claude", Some("claude-code")),
            Some(K::ClaudeCode)
        );
        assert_eq!(meta_kind("claude", None), Some(K::ClaudeCode));
        // Codex's two shapes
        assert_eq!(meta_kind("codex", Some("@openai/codex")), Some(K::Codex));
        assert_eq!(meta_kind("codex", None), Some(K::Codex));
        // Gemini CLI's two shapes (the bare bin gemini is not in the
        // list; the identification layer already screens it out)
        assert_eq!(
            meta_kind("gemini", Some("@google/gemini-cli")),
            Some(K::GeminiCli)
        );
        assert_eq!(meta_kind("gemini", Some("gemini-cli")), Some(K::GeminiCli));
        // In the list but no adapter: no probing
        assert_eq!(meta_kind("kimi", Some("@moonshot-ai/kimi-code")), None);
        assert_eq!(meta_kind("dsh", None), None);
        // Outside the list: no probing
        assert_eq!(meta_kind("ripgrep", Some("ripgrep")), None);
        // Package name wins when present (mirrors identification —
        // name-borrowing/colliding bins don't map)
        assert_eq!(meta_kind("claude", Some("@evil/claude-code")), None);
    }

    /// List repository-metadata matrix: idents of all three shapes
    /// aligned with identification semantics; private/unverified members
    /// (better missing than wrong) and non-list tools all return None
    #[test]
    fn known_repo_matrix() {
        // npm package shape and standalone bin shape point to one
        // repository
        assert_eq!(
            known_repo("codex", Some("@openai/codex")),
            Some("https://github.com/openai/codex")
        );
        assert_eq!(
            known_repo("codex", None),
            Some("https://github.com/openai/codex")
        );
        // opencode: the new organization name after migration
        // (gh-verified)
        assert_eq!(
            known_repo("opencode", Some("opencode-ai")),
            Some("https://github.com/anomalyco/opencode")
        );
        // Three idents in one group (iFlow)
        for ident in ["@iflow-ai/iflow-cli", "iflow-cli", "iflow"] {
            assert_eq!(
                known_repo(ident, None),
                Some("https://github.com/iflow-ai/iflow-cli")
            );
        }
        // In the list but repository unverified (claude-code private
        // 404): no address
        assert_eq!(
            known_repo("claude", Some("@anthropic-ai/claude-code")),
            None
        );
        // Outside the list: None
        assert_eq!(known_repo("gh", Some("gh")), None);
        // Package name wins when present (mirrors identification — a
        // name-borrowing bin doesn't drag out someone else's repository)
        assert_eq!(known_repo("opencode", Some("@evil/pkg")), None);
    }
}
