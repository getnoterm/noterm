//! PATH repair for the GUI process.
//!
//! A desktop app launched from Finder/launchd inherits a very narrow PATH
//! (/usr/bin:/bin:/usr/sbin:/sbin), while npm/cargo in a terminal rely on rc
//! files (nvm, brew shellenv and the like) to inject theirs: `$SHELL -l -c`
//! only picks up .zprofile, never .zshrc — dev mode launched from a terminal
//! inherits the whole environment and works fine, but a double-clicked
//! packaged build fails with "command not found" (exit 127).
//!
//! Fix: before the first service spawn, run `/usr/bin/env` once through a
//! login + interactive shell, capture the user's real PATH and cache it
//! in-process, then inject it explicitly at spawn time. We read an env dump
//! rather than `echo $PATH` so zsh/bash/fish are all treated alike (the
//! value printed by env is always colon-separated).

use std::process::Stdio;
use std::time::Duration;

use tokio::sync::OnceCell;

/// Timeout for a single shell probe: generous headroom for heavy rc files
/// (nvm loads slowly); on timeout fall through to the next fallback tier
const SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// Fallback directories when shell capture fails: Homebrew (Apple/Intel) +
/// system paths
const FALLBACK_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/opt/homebrew/sbin",
    "/usr/local/bin",
    "/usr/local/sbin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

static RESOLVED_PATH: OnceCell<String> = OnceCell::const_new();

/// The authoritative PATH from the user's shell (cached in-process, captured
/// on first call). Injected explicitly before spawning child processes: the
/// launchd PATH inherited by the GUI is not trustworthy.
pub async fn shell_path() -> String {
    RESOLVED_PATH
        .get_or_init(|| async {
            env_dump()
                .await
                .and_then(|d| extract_path(&d))
                .unwrap_or_else(|| fallback_path(&std::env::var("PATH").unwrap_or_default()))
        })
        .await
        .clone()
}

/// Full env dump from the user's shell (login + interactive tier first).
/// Variables beyond PATH — the proxy trio and friends — are read from here,
/// and this is deliberately **not cached**: after toggling a proxy tool
/// (Stargate/Clash) mid-session, PATH stays unchanged while the proxy
/// variables change; a permanent cache would freeze the pre-toggle world
/// forever. PATH itself still goes through the RESOLVED_PATH cache (paths
/// don't change mid-session).
pub(crate) async fn env_dump() -> Option<String> {
    resolve_via_shell().await
}

async fn resolve_via_shell() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    // Login + interactive: PATH injection from both .zprofile (brew) and
    // .zshrc (nvm) takes effect. Some rc files error out without a tty;
    // in that case retry one tier down with a plain login shell.
    if let Some(dump) = dump_shell(&shell, ["-l", "-i", "-c"]).await {
        return Some(dump);
    }
    dump_shell(&shell, ["-l", "-c"]).await
}

/// Run one shell tier and capture the full env dump (raw `/usr/bin/env`
/// output): environment variables other than PATH (the proxy trio, see the
/// proxy module) are read from the same dump
async fn dump_shell<const N: usize>(shell: &str, flags: [&str; N]) -> Option<String> {
    let mut args: Vec<&str> = flags.to_vec();
    args.push("/usr/bin/env");
    let mut probe = tokio::process::Command::new(shell);
    probe
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let out = tokio::time::timeout(SHELL_PROBE_TIMEOUT, probe.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Take the final value of a variable from the env dump: scan in reverse for
/// the last non-empty assignment line (rc noise is printed before the env,
/// and the last export wins after repeated overrides inside the shell); try
/// the lowercase and uppercase key once each, lowercase first (the dominant
/// form of http_proxy)
pub(crate) fn extract_var(env_dump: &str, lower: &str, upper: &str) -> Option<String> {
    let last = |key: &str| {
        env_dump
            .lines()
            .rev()
            .filter_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
            .map(str::trim)
            .find(|v| !v.is_empty())
            .map(str::to_string)
    };
    last(lower).or_else(|| last(upper))
}

/// Take the last `PATH=` line from the env dump: rc-file noise is printed
/// before the env, and the last export wins after repeated overrides inside
/// the shell.
fn extract_path(env_dump: &str) -> Option<String> {
    env_dump
        .lines()
        .rev()
        .filter_map(|l| l.strip_prefix("PATH="))
        .map(str::trim)
        .find(|p| !p.is_empty() && p.contains('/'))
        .map(str::to_string)
}

/// Append common tool directories to the inherited PATH (deduplicated):
/// if shell capture fails, at least keep Homebrew-installed node/go
/// findable.
fn fallback_path(inherited: &str) -> String {
    let mut parts: Vec<&str> = inherited.split(':').filter(|p| !p.is_empty()).collect();
    for dir in FALLBACK_DIRS {
        if !parts.contains(dir) {
            parts.push(dir);
        }
    }
    parts.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_path_takes_last_and_ignores_noise() {
        let dump = "loading nvm...\nPATH=/usr/bin:/bin\nHOME=/Users/x\nPATH=/opt/homebrew/bin:/Users/x/.nvm/versions/node/v22/bin:/usr/bin:/bin\n";
        assert_eq!(
            extract_path(dump).as_deref(),
            Some("/opt/homebrew/bin:/Users/x/.nvm/versions/node/v22/bin:/usr/bin:/bin")
        );
    }

    #[test]
    fn extract_path_rejects_empty_or_bogus() {
        assert_eq!(extract_path("PATH=\n"), None);
        assert_eq!(extract_path("PATH=no-colon\n"), None);
        assert_eq!(extract_path("HOME=/Users/x\n"), None);
        assert_eq!(extract_path(""), None);
    }

    #[test]
    fn extract_var_takes_last_prefers_lowercase() {
        let dump = "loading...\nhttp_proxy=http://a:1\nHTTP_PROXY=http://old:1\nhttp_proxy=http://b:2\nHOME=/Users/x\n";
        // Lowercase present: uppercase tier ignored; repeated assignments,
        // last one wins
        assert_eq!(
            extract_var(dump, "http_proxy", "HTTP_PROXY").as_deref(),
            Some("http://b:2")
        );
        // Use the uppercase tier when only it exists
        let upper_only = "HTTPS_PROXY=http://u:3\n";
        assert_eq!(
            extract_var(upper_only, "https_proxy", "HTTPS_PROXY").as_deref(),
            Some("http://u:3")
        );
        // Keys match whole-word at line start (prefix collisions not picked up)
        assert_eq!(extract_var("no_proxy_x=1\n", "no_proxy", "NO_PROXY"), None);
        // Empty values don't count
        assert_eq!(
            extract_var("all_proxy=\nALL_PROXY=\n", "all_proxy", "ALL_PROXY"),
            None
        );
    }

    #[test]
    fn fallback_appends_common_dirs_without_dup() {
        let merged = fallback_path("/usr/bin:/bin:/opt/homebrew/bin");
        assert!(merged.starts_with("/usr/bin:/bin:/opt/homebrew/bin"));
        assert!(merged.contains("/usr/local/bin"));
        // Directories already inherited are not appended again
        assert_eq!(merged.matches("/opt/homebrew/bin").count(), 1);
    }

    #[test]
    fn fallback_handles_empty_inherited() {
        assert_eq!(fallback_path(""), FALLBACK_DIRS.join(":"),);
    }
}
