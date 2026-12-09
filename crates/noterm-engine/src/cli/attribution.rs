//! Install attribution: evidence merging (confidence only goes up) and
//! post-hoc forensic parsers.
//!
//! macOS keeps no authoritative record of "who installed this", so
//! attribution is a forensics problem. The automatic layer has three kinds
//! of evidence:
//! - Agent report (MCP, the token is the identity) — high confidence;
//! - shell-history install command + birthtime timing match — medium
//!   confidence (an Agent's `bash -c` never writes interactive history, so
//!   a history hit points fairly strongly at a human install, but it is
//!   still inference, not presented as fact);
//! - global installs found in npm debug logs (when history is absent) —
//!   medium-low confidence (non-interactive install).
//!
//! Manual corrections (cli-user.json) are final; no automatic evidence
//! overwrites them.

use serde::{Deserialize, Serialize};

use super::Attribution;

/// One new piece of evidence
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Evidence {
    /// Install event reported by an Agent via MCP
    AgentReport { agent: String, at_ms: u64 },
    /// Install command hit in shell history (`command` is the raw text,
    /// `at_ms` the history timestamp)
    History { command: String, at_ms: Option<u64> },
    /// Non-interactive global install hit in npm debug logs (used only
    /// when history is absent)
    NpmLog { at_ms: Option<u64> },
}

/// Merge evidence into an existing attribution: confidence only goes up;
/// same-rank evidence never overwrites (first come, first served —
/// whichever of a report or a history inference appears first counts, and
/// repeated scans never fight each other).
pub fn merge(existing: Attribution, evidence: Evidence) -> Attribution {
    let incoming = from_evidence(&evidence);
    if incoming.rank() > existing.rank() {
        incoming
    } else {
        existing
    }
}

/// Merge two attribution results (rescan scenario: old cache vs. new
/// scan) — likewise only goes up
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
            evidence: Some(format!("Inferred from install history ({command})")),
            at_ms: *at_ms,
        },
        Evidence::NpmLog { at_ms } => Attribution {
            kind: super::AttributionKind::Inferred,
            agent: None,
            evidence: Some("npm install log (no interactive history)".to_string()),
            at_ms: *at_ms,
        },
    }
}

/// One install command hit in history
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryHit {
    /// Target name (npm package / brew formula / cargo crate / pipx
    /// package); **empty for script installs** — what curl|sh installs is
    /// decided by the script and the command names no target; pairing is
    /// left to the scan side's "repo tail contains the bin name + time
    /// window" matching
    pub target: String,
    pub command: String,
    pub at_ms: Option<u64>,
    /// Repository URL captured from a script install (curl … | sh)
    /// (recorded only when the URL parses into a repo identity; landing
    /// pages like get.deno.land don't parse and produce no evidence)
    pub script_repo: Option<String>,
}

/// Parse zsh interactive history, extracting global install commands.
///
/// Handles both lines with EXTENDED_HISTORY timestamps
/// (`: 1758000000:0;npm install -g foo`) and without; multi-line commands
/// continue via trailing backslash (only the first line is matched,
/// continuations are folded into the raw text). The input may contain
/// zsh meta-character encoding (0x83 etc.) — lossy text handling is
/// sufficient.
pub fn parse_history(text: &str) -> Vec<HistoryHit> {
    let mut hits = Vec::new();
    let mut pending: Option<String> = None; // continuation accumulator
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

/// Split the `: <epoch>:<duration>;<command>` header; non-matching lines
/// return (None, original line)
fn split_history_line(line: &str) -> (Option<u64>, Option<String>) {
    let Some(rest) = line.strip_prefix(':') else {
        return (None, Some(line.to_string()));
    };
    let Some((meta, command)) = rest.split_once(';') else {
        return (None, Some(line.to_string()));
    };
    // meta looks like " 1758000000:0"
    let ts = meta
        .split(':')
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|sec| sec.saturating_mul(1000));
    (ts, Some(command.to_string()))
}

/// Recognize install evidence from one command: first extract the target
/// name by package-manager shape, then fall back to curl|sh script-install
/// parsing (the two evidence kinds are consumed separately on the scan
/// side)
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

/// `curl -fsSL <url> | sh` / `wget -qO- <url> | bash` (including the
/// `| sudo sh` form): extract the first URL; when a git repository can be
/// recovered from it (raw.githubusercontent, github releases, cnb's /-/
/// paths, ...) record one script-install evidence. URLs that don't parse
/// into a repository (self-hosted landing pages like get.deno.land) are
/// not recorded — without a recoverable version channel the evidence has
/// no downstream use.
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

/// Command token sequence → install target name (either a bin name or a
/// package name can appear; table matching is up to the caller). Supported
/// shapes: `npm/pnpm/yarn/bun (global) install|i|add <target>`,
/// `sudo (npm|brew|cargo|pipx) install <target>`; brew's `--cask` installs
/// GUI apps, not CLIs — excluded.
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
                    // --cask before the target → GUI app install, skip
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

/// Skip flags (-g/--global/--force/-f…), take the first non-flag
/// argument; strip the "@version" suffix (a scoped package name's @ is at
/// the start and must not be harmed)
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

/// Global-install event from npm debug logs (the argv line)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NpmLogHit {
    pub target: String,
    pub at_ms: Option<u64>,
}

/// Parse npm debug-log text, extracting global-install argv.
/// Sample line: `7 verbose argv "install" "--global" "agentsmesh@0.39.0"`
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

/// Timestamp from an npm log filename: `2026-09-20T13_52_52_139Z-debug-0.log`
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

/// Whether a history hit matches the install time (install commands
/// precede birthtime by seconds to hours; minute-level clock skew is
/// tolerated — millisecond truncation and filesystem time precision both
/// introduce small deltas). Timestamp-less history also counts as a hit
/// (target-name matching is already strong enough; time is bonus, not a
/// gate).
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
        // Above Inferred, only Agent/Manual can still upgrade
        let b = merge(a.clone(), Evidence::NpmLog { at_ms: None });
        assert_eq!(b, a, "same rank does not overwrite");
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
                // brew --cask installs a GUI app, excluded
                ("ripgrep".into(), Some(1758000100000)),
                ("firebase-tools".into(), None),
                // ls is not an install
            ]
        );
    }

    /// curl|sh script installs: evidence recorded when a repository can be
    /// recovered (target empty + script_repo set); unrecoverable ones
    /// (get.deno.land) are not recorded; package-manager commands take
    /// priority over script parsing
    #[test]
    fn history_parses_script_installs() {
        let text = ": 1758000000:0;curl -fsSL https://cnb.cool/tapd.cn/skills/tapd-cli/-/git/raw/main/install.sh | sh\n\
                    : 1758000100:0;curl -fsSL https://get.deno.land/install.sh | sh\n\
                    : 1758000200:0;wget -qO- https://raw.githubusercontent.com/o/r/main/x.sh | sudo bash\n\
                    : 1758000300:0;curl -fsSL https://github.com/o/r/releases/download/v1/install.sh -o /tmp/i.sh";
        let hits = parse_history(text);
        // The fourth entry doesn't pipe to a shell — just a download, not
        // install evidence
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
        // The recovered repository parses into an identity (the scan side
        // pairs tools with this)
        assert!(super::super::parse_repo_url(hits[0].script_repo.as_deref().unwrap()).is_some());
    }

    #[test]
    fn history_scoped_package_keeps_scope() {
        let hits = parse_history("npm install -g @anthropic-ai/claude-code");
        assert_eq!(hits[0].target, "@anthropic-ai/claude-code");
        // @version suffix stripped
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
        assert!(history_matches_birthtime(Some(birth + 5_000), at)); // slight clock skew tolerated too
        assert!(!history_matches_birthtime(Some(birth - 9 * 3_600_000), at));
        assert!(history_matches_birthtime(None, at));
    }
}
