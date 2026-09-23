//! 安装归因：证据合并（置信度只升不降）与事后取证解析器。
//!
//! macOS 没有"谁装的"权威记录，归因是取证问题。自动层证据三类：
//! - Agent 上报（MCP，token 即身份）——高置信；
//! - shell 历史安装命令 + birthtime 时间吻合——中置信（Agent 的 `bash -c`
//!   不写交互历史，历史命中可较强地指向人装，但仍是推断，不装作事实）；
//! - npm 调试日志中的全局安装（历史缺席时）——中低置信（非交互安装）。
//!
//! 人工修正（cli-user.json）为终局，任何自动证据不再改写。

use serde::{Deserialize, Serialize};

use super::Attribution;

/// 一次新证据
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Evidence {
    /// Agent 经 MCP 上报的安装事件
    AgentReport { agent: String, at_ms: u64 },
    /// shell 历史命中安装命令（`command` 为原文，`at_ms` 为历史时间戳）
    History { command: String, at_ms: Option<u64> },
    /// npm 调试日志命中非交互全局安装（历史缺席时才用）
    NpmLog { at_ms: Option<u64> },
}

/// 合并证据到既有归因：置信度只升不降；同级证据不覆盖（先到先得，
/// 上报与历史推断谁先出现都算数，反复扫描不会互相打架）。
pub fn merge(existing: Attribution, evidence: Evidence) -> Attribution {
    let incoming = from_evidence(&evidence);
    if incoming.rank() > existing.rank() {
        incoming
    } else {
        existing
    }
}

/// 两个归因结果合并（重扫场景：旧缓存 vs 新扫描）——同样只升不降
pub fn merge_attribution(existing: Attribution, incoming: Attribution) -> Attribution {
    if incoming.rank() > existing.rank() {
        incoming
    } else {
        existing
    }
}

fn from_evidence(e: &Evidence) -> Attribution {
    match e {
        Evidence::AgentReport { agent, at_ms } => Attribution {
            kind: super::AttributionKind::Agent,
            agent: Some(agent.clone()),
            evidence: None,
            at_ms: Some(*at_ms),
        },
        Evidence::History { command, at_ms } => Attribution {
            kind: super::AttributionKind::Inferred,
            agent: None,
            evidence: Some(format!("据安装记录推断（{command}）")),
            at_ms: *at_ms,
        },
        Evidence::NpmLog { at_ms } => Attribution {
            kind: super::AttributionKind::Inferred,
            agent: None,
            evidence: Some("npm 安装记录（无交互历史）".to_string()),
            at_ms: *at_ms,
        },
    }
}

/// 历史中命中的一条安装命令
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryHit {
    /// 目标名（npm 包名 / brew formula / cargo crate / pipx 包）；
    /// **脚本安装时为空**——curl|sh 装什么由脚本决定，命令不点名目标，
    /// 交给 scan 侧"仓库尾段含 bin 名 + 时间窗"配对
    pub target: String,
    pub command: String,
    pub at_ms: Option<u64>,
    /// 脚本安装（curl … | sh）捕获的仓库 URL（解析得出仓库身份才记录；
    /// get.deno.land 这类落地页解析不出，不产生证据）
    pub script_repo: Option<String>,
}

/// 解析 zsh 交互历史，抽取全局安装命令。
///
/// 支持带 EXTENDED_HISTORY 时间戳（`: 1758000000:0;npm install -g foo`）
/// 与无时间戳两种行；多行命令以结尾反斜杠续行（只取首行做匹配，续行并入原文）。
/// 输入可能含 zsh 元字符编码（0x83 等），按 lossy 文本处理足够。
pub fn parse_history(text: &str) -> Vec<HistoryHit> {
    let mut hits = Vec::new();
    let mut pending: Option<String> = None; // 续行累积
    for raw_line in text.lines() {
        let line = raw_line.trim_start_matches('\u{0}');
        if let Some(mut cmd) = pending.take() {
            cmd.push(' ');
            cmd.push_str(line);
            if line.ends_with('\\') {
                cmd.pop();
                pending = Some(cmd);
                continue;
            }
            if let Some(hit) = match_any_install(&cmd, None) {
                hits.push(hit);
            }
            continue;
        }
        let (ts, command) = split_history_line(line);
        let Some(command) = command else { continue };
        if command.ends_with('\\') {
            let mut head = command.to_string();
            head.pop();
            pending = Some(head);
            continue;
        }
        if let Some(hit) = match_any_install(&command, ts) {
            hits.push(hit);
        }
    }
    hits
}

/// 拆 `: <epoch>:<duration>;<command}` 头；非该格式返回 (None, 原行)
fn split_history_line(line: &str) -> (Option<u64>, Option<String>) {
    let Some(rest) = line.strip_prefix(':') else {
        return (None, Some(line.to_string()));
    };
    let Some((meta, command)) = rest.split_once(';') else {
        return (None, Some(line.to_string()));
    };
    // meta 形如 " 1758000000:0"
    let ts = meta
        .split(':')
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|sec| sec.saturating_mul(1000));
    (ts, Some(command.to_string()))
}

/// 从一条命令里识别安装证据：先按包管理器形态抽目标名，抽不到再按
/// curl|sh 脚本安装解析（两类证据在 scan 侧分开消费）
fn match_any_install(command: &str, at_ms: Option<u64>) -> Option<HistoryHit> {
    if let Some(hit) = match_install_command(command, at_ms) {
        return Some(hit);
    }
    match_script_install(command, at_ms)
}

fn match_install_command(command: &str, at_ms: Option<u64>) -> Option<HistoryHit> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let target = install_target(&tokens)?;
    Some(HistoryHit {
        target: target.to_string(),
        command: command.to_string(),
        at_ms,
        script_repo: None,
    })
}

/// `curl -fsSL <url> | sh` / `wget -qO- <url> | bash`（含 `| sudo sh` 形态）：
/// 提取首个 URL，能从中回推出 git 仓库的（raw.githubusercontent、github
/// releases、cnb 的 /-/ 路径……）记一条脚本安装证据。URL 解析不出仓库的
/// （get.deno.land 等自建落地页）不记——回推不出版本通道，证据无下游。
fn match_script_install(command: &str, at_ms: Option<u64>) -> Option<HistoryHit> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let pipes_to_shell = tokens.windows(2).any(|w| {
        if w[0] != "|" {
            return false;
        }
        matches!(w[1], "sh" | "bash" | "zsh" | "sudo")
    });
    if !pipes_to_shell {
        return None;
    }
    if !tokens.iter().any(|t| *t == "curl" || *t == "wget") {
        return None;
    }
    let url = tokens
        .iter()
        .find(|t| t.starts_with("http://") || t.starts_with("https://"))?
        .trim_matches(|c| c == '"' || c == '\'');
    super::parse_repo_url(url)?;
    Some(HistoryHit {
        target: String::new(),
        command: command.to_string(),
        at_ms,
        script_repo: Some(url.to_string()),
    })
}

/// 命令 token 序列 → 安装目标名（bin 名或包名都可能出现，交给调用方对表匹配）。
/// 支持的形态：`npm/pnpm/yarn/bun (global) install|i|add <target>`、
/// `sudo (npm|brew|cargo|pipx) install <target>`；brew 的 `--cask` 安装的是
/// GUI 应用不是 CLI，排除。
fn install_target<'a>(tokens: &[&'a str]) -> Option<&'a str> {
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "npm" | "pnpm" | "yarn" | "bun" => {
                let mut j = i + 1;
                if tokens.get(j) == Some(&"global") {
                    j += 1;
                }
                if matches!(tokens.get(j), Some(&"install") | Some(&"i") | Some(&"add")) {
                    return scan_flags(tokens, j + 1);
                }
                i = j.max(i + 1);
            }
            "brew" => {
                if tokens.get(i + 1) == Some(&"install") {
                    // --cask 在目标之前出现 → GUI 应用安装，跳过
                    let rest = &tokens[i + 2..];
                    if rest
                        .iter()
                        .take_while(|t| t.starts_with('-'))
                        .any(|t| *t == "--cask")
                    {
                        return None;
                    }
                    return scan_flags(tokens, i + 2);
                }
                i += 2;
            }
            "cargo" | "pipx" => {
                if tokens.get(i + 1) == Some(&"install") {
                    return scan_flags(tokens, i + 2);
                }
                i += 2;
            }
            "sudo" => i += 1,
            _ => i += 1,
        }
    }
    None
}

/// 跳过 flags（-g/--global/--force/-f…），取第一个非 flag 参数；
/// 剥 "@version" 后缀（scoped 包名的 @ 在开头，不能误伤）
fn scan_flags<'a>(tokens: &[&'a str], from: usize) -> Option<&'a str> {
    tokens[from..]
        .iter()
        .find(|t| !t.starts_with('-'))
        .map(|t| match t.find('@') {
            Some(i) if i > 0 => &t[..i],
            _ => t,
        })
        .filter(|t| !t.is_empty())
}

/// npm 调试日志里的全局安装事件（argv 行）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmLogHit {
    pub target: String,
    pub at_ms: Option<u64>,
}

/// 解析 npm 调试日志文本，抽取全局安装 argv。
/// 行样例：`7 verbose argv "install" "--global" "agentsmesh@0.39.0"`
pub fn parse_npm_log(text: &str) -> Vec<NpmLogHit> {
    let mut hits = Vec::new();
    for line in text.lines() {
        let Some((_, argv_part)) = line.split_once("verbose argv") else {
            continue;
        };
        let argv: Vec<String> = argv_part
            .split('"')
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != " ")
            .map(str::to_string)
            .collect();
        if argv.first().is_none_or(|a| a != "install") {
            continue;
        }
        if !argv.iter().any(|a| a == "-g" || a == "--global") {
            continue;
        }
        if let Some(target) = argv.iter().skip(1).find(|a| !a.starts_with('-')) {
            let name = target.split('@').next().unwrap_or(target);
            if !name.is_empty() {
                hits.push(NpmLogHit {
                    target: name.to_string(),
                    at_ms: None,
                });
            }
        }
    }
    hits
}

/// npm 日志文件名里的时间戳：`2026-09-20T13_52_52_139Z-debug-0.log`
pub fn npm_log_filename_ms(filename: &str) -> Option<u64> {
    use std::str::FromStr as _;
    let stamp = filename.split_once("-debug")?.0;
    let (date, time) = stamp.split_once('T')?;
    let time = time.trim_end_matches('Z');
    let parts: Vec<&str> = time.split('_').collect();
    let iso = format!(
        "{date}T{}:{}:{}.{}Z",
        parts.first()?,
        *parts.get(1)?,
        *parts.get(2)?,
        parts.get(3).unwrap_or(&"0")
    );
    jiff::Timestamp::from_str(&iso)
        .ok()
        .map(|t| t.as_millisecond() as u64)
}

/// 历史命中与安装时间是否吻合（安装命令先于 birthtime 数秒到数小时；
/// 容忍分钟级时钟偏移——毫秒截断与文件系统时间精度都有微差）。
/// 无时间戳的历史也算命中（目标名匹配已足够强，时间只是加分项不设门槛）。
pub fn history_matches_birthtime(hit_at_ms: Option<u64>, installed_at_ms: Option<u64>) -> bool {
    match (hit_at_ms, installed_at_ms) {
        (Some(cmd), Some(birth)) => {
            let delta = birth as i64 - cmd as i64;
            (-10 * 60 * 1000..=6 * 3600 * 1000).contains(&delta)
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_upgrades_only() {
        let unknown = Attribution::unknown();
        let a = merge(
            unknown,
            Evidence::History {
                command: "brew install gh".into(),
                at_ms: None,
            },
        );
        assert_eq!(a.kind, super::super::AttributionKind::Inferred);
        // Inferred 之上只有 Agent/Manual 能再升
        let b = merge(a.clone(), Evidence::NpmLog { at_ms: None });
        assert_eq!(b, a, "同级不覆盖");
        let c = merge(
            b,
            Evidence::AgentReport {
                agent: "Claude Code".into(),
                at_ms: 1,
            },
        );
        assert_eq!(c.kind, super::super::AttributionKind::Agent);
    }

    #[test]
    fn history_parses_extended_and_plain() {
        let text = ": 1758000000:0;npm install -g agentsmesh\n\
                    brew install --cask flutter\\\n--app-dir=/Applications\n\
                    : 1758000100:0;sudo cargo install ripgrep --locked\n\
                    plain: yarn global add firebase-tools\n\
                    : 1758000200:0;npm ls -g";
        let hits = parse_history(text);
        let targets: Vec<(String, Option<u64>)> =
            hits.into_iter().map(|h| (h.target, h.at_ms)).collect();
        assert_eq!(
            targets,
            vec![
                ("agentsmesh".into(), Some(1758000000000)),
                // brew --cask 装的是 GUI 应用，排除
                ("ripgrep".into(), Some(1758000100000)),
                ("firebase-tools".into(), None),
                // ls 不是安装
            ]
        );
    }

    /// curl|sh 脚本安装：能回推出仓库的记证据（target 空 + script_repo 有值），
    /// 回推不出的（get.deno.land）不记；包管理器命令优先于脚本解析
    #[test]
    fn history_parses_script_installs() {
        let text = ": 1758000000:0;curl -fsSL https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh | sh\n\
                    : 1758000100:0;curl -fsSL https://get.deno.land/install.sh | sh\n\
                    : 1758000200:0;wget -qO- https://raw.githubusercontent.com/o/r/main/x.sh | sudo bash\n\
                    : 1758000300:0;curl -fsSL https://github.com/o/r/releases/download/v1/install.sh -o /tmp/i.sh";
        let hits = parse_history(text);
        // 第四条没有管道到 shell——只是下载，不算安装证据
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].target, "");
        assert_eq!(
            hits[0].script_repo.as_deref(),
            Some("https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh")
        );
        assert_eq!(
            hits[1].script_repo.as_deref(),
            Some("https://raw.githubusercontent.com/o/r/main/x.sh")
        );
        // 从回推出的仓库能解析出身份（scan 侧据此配对工具）
        assert!(super::super::parse_repo_url(hits[0].script_repo.as_deref().unwrap()).is_some());
    }

    #[test]
    fn history_scoped_package_keeps_scope() {
        let hits = parse_history("npm install -g @anthropic-ai/claude-code");
        assert_eq!(hits[0].target, "@anthropic-ai/claude-code");
        // @version 后缀剥掉
        let hits = parse_history(": 1:0;npm i -g pnpm@10.2.0");
        assert_eq!(hits[0].target, "pnpm");
    }
    #[test]
    fn npm_log_parses_argv() {
        let text = "0 silly logfile cleaning\n\
                    7 verbose argv \"install\" \"--global\" \"agentsmesh@0.39.0\"\n\
                    7 verbose argv \"list\" \"--global\" \"agentsmesh\" \"--depth\" \"0\"\n";
        let hits = parse_npm_log(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].target, "agentsmesh");
    }

    #[test]
    fn npm_log_filename_timestamp() {
        let ms = npm_log_filename_ms("2026-09-20T13_52_52_139Z-debug-0.log");
        assert!(ms.is_some());
        assert!(ms.unwrap() > 1_700_000_000_000);
        assert!(npm_log_filename_ms("garbage.log").is_none());
    }

    #[test]
    fn birthtime_window_is_forward_looking() {
        let birth = 1_758_000_000_000u64;
        let at = Some(birth);
        assert!(history_matches_birthtime(Some(birth - 60_000), at));
        assert!(history_matches_birthtime(Some(birth + 5_000), at)); // 时钟微偏也容忍
        assert!(!history_matches_birthtime(Some(birth - 9 * 3_600_000), at));
        assert!(history_matches_birthtime(None, at));
    }
}
