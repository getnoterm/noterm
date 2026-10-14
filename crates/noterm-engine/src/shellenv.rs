//! GUI 进程的 PATH 修补。
//!
//! 从 Finder/launchd 启动的桌面应用继承的是极窄 PATH（/usr/bin:/bin:/usr/sbin:/sbin），
//! 而终端里的 npm/cargo（nvm、brew shellenv 之类）靠 rc 文件注入：`$SHELL -l -c`
//! 只吃 .zprofile 一级，覆盖不到 .zshrc——dev 模式从终端启动时整个环境被继承所以
//! 正常，打包后双击启动就表现为 "command not found"（exit 127）。
//!
//! 方案：首次启动服务前用「登录 + 交互式」shell 跑一次 `/usr/bin/env`，抓取用户
//! 真实 PATH 并进程内缓存，spawn 时显式注入。走 env 转储而非 `echo $PATH`，
//! 是为了对 zsh/bash/fish 一视同仁（env 打印的终值永远是冒号分隔）。

use std::process::Stdio;
use std::time::Duration;

use tokio::sync::OnceCell;

/// 单次 shell 探测的超时：重 rc（nvm 慢加载）给足余量，超时即走下一档兜底
const SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// shell 抓取失败时的兜底目录：Homebrew（Apple/Intel）+ 系统路径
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

/// 用户 shell 的权威 PATH（进程内缓存，首次调用时抓取）。
/// spawn 子进程前显式注入：GUI 继承的 launchd PATH 不可信。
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

/// 用户 shell 的完整 env 转储（登录+交互式档优先）。代理三件套等 PATH 之外
/// 的变量从这里取——**不缓存**：代理工具（星际之门/Clash）中途开关后，
/// PATH 不变而代理变量变了，终身缓存会把开关前的世界永久定格。
/// PATH 本身仍走 RESOLVED_PATH 缓存（路径不会中途变）。
pub(crate) async fn env_dump() -> Option<String> {
    resolve_via_shell().await
}

async fn resolve_via_shell() -> Option<String> {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
    // 登录 + 交互式：.zprofile（brew）与 .zshrc（nvm）的 PATH 注入都生效。
    // 个别 rc 在无 tty 环境报错退出时，退纯登录 shell 再试一档。
    if let Some(dump) = dump_shell(&shell, ["-l", "-i", "-c"]).await {
        return Some(dump);
    }
    dump_shell(&shell, ["-l", "-c"]).await
}

/// 跑一档 shell 拿完整 env 转储（`/usr/bin/env` 输出原文）：PATH 之外的
/// 环境变量（代理三件套，见 proxy 模块）也从同一份转储里取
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

/// 取 env 转储中某变量的终值：倒序取最后一个非空赋值行（rc 杂音输出在
/// env 之前、shell 内多次覆盖 export 后最后一个才是最终值）；键按
/// 小写/大写两档各试一次，小写优先（http_proxy 的主流形态）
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

/// 取 env 转储中最后一个 `PATH=` 行：rc 文件的杂音输出出现在 env 之前，
/// shell 内多次覆盖 export 后最后一个才是最终值。
fn extract_path(env_dump: &str) -> Option<String> {
    env_dump
        .lines()
        .rev()
        .filter_map(|l| l.strip_prefix("PATH="))
        .map(str::trim)
        .find(|p| !p.is_empty() && p.contains('/'))
        .map(str::to_string)
}

/// 继承 PATH 补上常见工具目录（去重）：shell 抓取失败时至少保证
/// Homebrew 安装的 node/go 等可被找到。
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
        // 小写存在时忽略大写档；多次赋值取最后一个
        assert_eq!(
            extract_var(dump, "http_proxy", "HTTP_PROXY").as_deref(),
            Some("http://b:2")
        );
        // 只剩大写档时用大写
        let upper_only = "HTTPS_PROXY=http://u:3\n";
        assert_eq!(
            extract_var(upper_only, "https_proxy", "HTTPS_PROXY").as_deref(),
            Some("http://u:3")
        );
        // 键只做行首整词匹配（前缀撞名不误收）
        assert_eq!(extract_var("no_proxy_x=1\n", "no_proxy", "NO_PROXY"), None);
        // 空值不算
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
        // 继承里的目录不重复追加
        assert_eq!(merged.matches("/opt/homebrew/bin").count(), 1);
    }

    #[test]
    fn fallback_handles_empty_inherited() {
        assert_eq!(fallback_path(""), FALLBACK_DIRS.join(":"),);
    }
}
